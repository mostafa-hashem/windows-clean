mod glass;
mod native;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::ptr::null_mut;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use crate::app_icons::Resolver;
use crate::cleanup::{self, Candidate, CleanupResult, Kind, Plan, PreviewItem};
use crate::inventory::{self, App, Catalog, Identity, UninstallResult, Uninstaller};
use crate::strings as copy;
use crate::win::{Handle, icons, shell, wide};

use glass::{InvalidateRect, Motion, Theme};
use native::*;
use view::*;

const WORK_TIMER: usize = 1;
const FRAME_TIMER: usize = 2;
const HOVER_TIMER: usize = 3;
const LIST_ITEM_CHANGED: u32 = (-101_i32) as u32;
const SEARCH_SHORTCUT: u16 = 115;

enum Work {
    Catalog(Catalog),
    Settings(io::Result<()>),
    Uninstalled {
        app: Box<App>,
        result: io::Result<UninstallResult>,
        review: Option<io::Result<Vec<Candidate>>>,
    },
    Cleaned {
        attempted: usize,
        result: io::Result<CleanupResult>,
    },
}

struct Review {
    app: App,
    candidates: Vec<Candidate>,
}

enum Pending {
    Uninstall(Box<App>),
    Cleanup {
        app: Box<App>,
        choices: Vec<Candidate>,
    },
}

struct FallbackIcons {
    application: Option<icons::Icon>,
    installer: Option<icons::Icon>,
}

impl FallbackIcons {
    fn new(size: u16) -> Self {
        Self {
            application: icons::Icon::stock(icons::StockKind::Application, size),
            installer: icons::Icon::stock(icons::StockKind::Installer, size),
        }
    }

    fn for_app(&self, app: &App) -> Option<&icons::Icon> {
        match app.uninstaller {
            Uninstaller::Msi(_) => self.installer.as_ref().or(self.application.as_ref()),
            _ => self.application.as_ref(),
        }
    }
}

fn icon_size(dpi: i32) -> u16 {
    (32 * dpi / 96).clamp(16, 256) as u16
}

struct State {
    window: Handle,
    dpi: i32,
    controls: Controls,
    fonts: Fonts,
    theme: Theme,
    motion: Motion,
    filter: Filter,
    hovered: Handle,
    previous_hovered: Handle,
    brand: Handle,
    fallback_icons: FallbackIcons,
    apps: Vec<App>,
    icons: HashMap<Identity, icons::Icon>,
    icon_worker: Option<Receiver<(Identity, Option<icons::Icon>)>>,
    filtered: Vec<usize>,
    preview_app: Option<Identity>,
    preview_items: Vec<PreviewItem>,
    preview_loading: bool,
    preview_worker: Option<(Identity, Receiver<io::Result<Vec<PreviewItem>>>)>,
    review: Option<Review>,
    pending: Option<Pending>,
    work: Option<Receiver<Work>>,
}

impl State {
    fn appearance(&self) -> Appearance<'_> {
        let (width, height) = client_size(self.window);
        Appearance {
            theme: &self.theme,
            fonts: &self.fonts,
            layout: Layout::new(width, height, self.dpi),
            filter: self.filter,
            hovered: self.hovered,
            previous_hovered: self.previous_hovered,
            brand: self.brand,
        }
    }

    fn layout(&self) {
        self.controls
            .layout(self.appearance().layout, self.review.is_some());
        self.redraw();
    }

    fn redraw(&self) {
        unsafe { InvalidateRect(self.window, std::ptr::null(), 0) };
    }

    fn set_motion(&mut self) {
        self.motion.work(self.work.is_some());
        if self.motion.active() && self.theme.motion_enabled {
            unsafe { SetTimer(self.window, FRAME_TIMER, 16, null_mut()) };
        }
        self.redraw();
    }

    fn frame(&self) {
        let layout = self.appearance().layout;
        unsafe {
            if self.motion.recent_reveal() {
                InvalidateRect(self.window, &layout.hero, 0);
                for control in [
                    self.controls.app_name,
                    self.controls.details,
                    self.controls.uninstall,
                    self.controls.confirm,
                    self.controls.cancel,
                ] {
                    InvalidateRect(control.0, std::ptr::null(), 0);
                }
            }
            if self.work.is_some() {
                InvalidateRect(self.window, &layout.header, 0);
            }
            if self.motion.recent_hover() {
                self.controls
                    .invalidate_buttons(self.previous_hovered, self.hovered);
            }
            if !self.motion.active() || !self.theme.motion_enabled {
                KillTimer(self.window, FRAME_TIMER);
            }
        }
    }

    fn hover(&mut self) {
        let hovered = self.controls.known_button(hovered_window());
        if hovered != self.hovered {
            self.controls
                .invalidate_buttons(self.previous_hovered, self.hovered);
            self.previous_hovered = self.hovered;
            self.hovered = hovered;
            self.controls
                .invalidate_buttons(self.previous_hovered, self.hovered);
            self.motion.hover();
            if self.theme.motion_enabled {
                unsafe { SetTimer(self.window, FRAME_TIMER, 16, null_mut()) };
            }
        }
    }

    fn theme_changed(&mut self) {
        self.theme = Theme::system();
        self.theme.apply_caption(self.window);
        self.controls.apply_theme(&self.theme);
        self.set_motion();
        self.layout();
    }

    fn draw_item(&self, item: &DrawItem) {
        let style = self.appearance();
        match item.id as u16 {
            APPS_ID => {
                let app = self
                    .filtered
                    .get(item.index as usize)
                    .and_then(|row| self.apps.get(*row));
                let icon = app.and_then(|app| {
                    self.icons
                        .get(&app.id)
                        .or_else(|| self.fallback_icons.for_app(app))
                });
                style.draw_app(item, app, icon);
            }
            REFRESH_ID | SETTINGS_ID | UNINSTALL_ID | CLEAN_ID | DONE_ID | CLEAR_ID | ALL_ID
            | DESKTOP_ID | STORE_ID | CONFIRM_ID | CANCEL_ID => {
                style.draw_button(item, &self.motion);
            }
            _ => style.draw_label(item, &self.motion),
        }
    }

    fn request_preview(&mut self) {
        if self.review.is_some() {
            return;
        }
        let Some(app) = self.selected().cloned() else {
            if self.preview_app.is_some() || !self.preview_items.is_empty() || self.preview_loading
            {
                self.preview_app = None;
                self.preview_items.clear();
                self.preview_loading = false;
                self.preview_worker = None;
                self.render_panel();
            }
            return;
        };
        if self.preview_app.as_ref() == Some(&app.id) {
            return;
        }
        self.preview_app = Some(app.id.clone());
        self.preview_items.clear();
        self.preview_worker = None;
        if !app.classic() {
            self.preview_loading = false;
            self.render_panel();
            return;
        }
        self.preview_loading = true;
        let (sender, receiver) = mpsc::channel();
        let id = app.id.clone();
        if thread::Builder::new()
            .name("app-preview".into())
            .spawn(move || {
                drop(sender.send(cleanup::preview(&app)));
            })
            .is_ok()
        {
            self.preview_worker = Some((id, receiver));
        } else {
            self.preview_loading = false;
        }
        self.render_panel();
    }

    fn poll_preview(&mut self) {
        let Some((id, receiver)) = &self.preview_worker else {
            return;
        };
        match receiver.try_recv() {
            Ok(result) => {
                let id = id.clone();
                self.preview_worker = None;
                self.preview_loading = false;
                if self.review.is_none() && self.preview_app.as_ref() == Some(&id) {
                    self.preview_items = result.unwrap_or_default();
                    self.render_panel();
                    self.actions();
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.preview_worker = None;
                self.preview_loading = false;
                if self.review.is_none() {
                    self.render_panel();
                    self.actions();
                }
            }
        }
    }

    fn start_work(&mut self, status: &str, task: impl FnOnce() -> Work + Send + 'static) {
        if self.work.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new().spawn(move || {
            // A disconnected receiver means the window has already closed.
            drop(sender.send(task()));
        }) {
            Ok(_) => {
                self.work = Some(receiver);
                self.controls.status.text(status);
                self.actions();
                self.set_motion();
            }
            Err(error) => self.show_error(&error),
        }
    }

    fn refresh(&mut self) {
        if self.review.is_none() && self.pending.is_none() {
            self.start_work(copy::LOADING, || Work::Catalog(inventory::catalog()));
        }
    }

    fn poll(&mut self) {
        let Some(work) = &self.work else { return };
        let incoming = work.try_recv();
        let message = match incoming {
            Ok(message) => message,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.work = None;
                self.controls.status.text(copy::WORKER_STOPPED);
                self.actions();
                self.set_motion();
                return;
            }
        };
        self.work = None;
        self.set_motion();
        match message {
            Work::Catalog(catalog) => self.show_catalog(catalog),
            Work::Settings(Ok(())) => self.controls.status.text(""),
            Work::Settings(Err(error)) => self.show_error(&error),
            Work::Uninstalled {
                app,
                result,
                review,
            } => self.uninstalled(&app, result, review),
            Work::Cleaned { attempted, result } => self.cleaned(attempted, result),
        }
        self.actions();
    }

    fn show_catalog(&mut self, catalog: Catalog) {
        if catalog.classic_error.is_none() {
            self.apps.retain(|app| !app.classic());
        }
        if catalog.package_error.is_none() {
            self.apps.retain(App::classic);
        }
        self.apps
            .extend(catalog.apps.into_iter().filter(|app| app.visible));
        self.apps.sort_by_cached_key(|app| app.name.to_lowercase());
        self.icons
            .retain(|id, _| self.apps.iter().any(|app| &app.id == id));
        self.resolve_icons();
        self.populate_apps();
        self.controls.status.text(
            if catalog.classic_error.is_none() && catalog.package_error.is_none() {
                ""
            } else {
                copy::INVENTORY_PARTIAL
            },
        );
    }

    fn resolve_icons(&mut self) {
        self.icon_worker = None;
        let apps = self.apps.clone();
        let size = icon_size(self.dpi);
        let (sender, receiver) = mpsc::sync_channel(48);
        if thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                let mut resolver = Resolver::new(size);
                let mut pending = Vec::new();
                for app in apps {
                    if let Some(image) = resolver.load_published(&app) {
                        if sender.send((app.id, Some(image))).is_err() {
                            return;
                        }
                    } else {
                        pending.push(app);
                    }
                }
                for app in pending {
                    let image = resolver.load_local_match(&app);
                    if sender.send((app.id, image)).is_err() {
                        break;
                    }
                }
            })
            .is_ok()
        {
            self.icon_worker = Some(receiver);
        }
    }

    fn poll_icons(&mut self) {
        let Some(receiver) = &self.icon_worker else {
            return;
        };
        let mut redraw = false;
        for _ in 0..64 {
            match receiver.try_recv() {
                Ok((id, image)) => {
                    if let Some(image) = image.filter(|_| self.apps.iter().any(|app| app.id == id))
                    {
                        self.icons.insert(id, image);
                        redraw = true;
                    } else {
                        redraw |= self.icons.remove(&id).is_some();
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.icon_worker = None;
                    break;
                }
            }
        }
        if redraw {
            unsafe { InvalidateRect(self.controls.apps.0, std::ptr::null(), 0) };
        }
    }

    fn selected(&self) -> Option<&App> {
        let row = self.controls.apps.send(0x0188, 0, 0);
        let row = usize::try_from(row).ok()?;
        self.apps.get(*self.filtered.get(row)?)
    }

    fn populate_apps(&mut self) {
        let query = self.controls.search.read_text().trim().to_lowercase();
        let list = self.controls.apps;
        list.send(0x000b, 0, 0);
        list.send(0x0184, 0, 0);
        self.filtered.clear();
        for (index, app) in self.apps.iter().enumerate() {
            if self.filter.includes(app)
                && (app.name.to_lowercase().contains(&query)
                    || app.publisher.to_lowercase().contains(&query))
            {
                let name = wide(&app.name);
                if list.send(0x0180, 0, name.as_ptr() as isize) >= 0 {
                    self.filtered.push(index);
                }
            }
        }
        list.send(0x000b, 1, 0);
        let empty = self.filtered.is_empty();
        list.show(!empty);
        self.controls.search_empty.show(empty);
        self.controls.clear.show(!query.is_empty());
        unsafe { InvalidateRect(list.0, std::ptr::null(), 0) };
        self.controls
            .count
            .text(&copy::apps_count(self.filtered.len(), self.apps.len()));
        self.details();
        self.request_preview();
        self.redraw();
    }

    fn filter(&mut self, new_filter: Filter) {
        if self.filter == new_filter
            || self.work.is_some()
            || self.review.is_some()
            || self.pending.is_some()
        {
            return;
        }
        self.filter = new_filter;
        self.populate_apps();
        for control in self.controls.filters {
            unsafe { InvalidateRect(control.0, std::ptr::null(), 0) };
        }
        self.actions();
    }

    fn details(&self) {
        self.controls.uninstall.show(self.pending.is_none());
        self.controls.confirm.show(self.pending.is_some());
        self.controls.cancel.show(self.pending.is_some());
        match &self.pending {
            Some(Pending::Uninstall(app)) => {
                self.controls.app_name.text(copy::CONFIRM_UNINSTALL);
                self.controls.details.text(&copy::uninstall_warning(app));
                return;
            }
            Some(Pending::Cleanup { choices, .. }) => {
                let android = choices.iter().any(|item| item.kind() == Kind::AndroidData);
                let settings = choices
                    .iter()
                    .any(|item| item.kind() == Kind::RegistrySettings);
                self.controls.app_name.text(copy::CONFIRM_CLEANUP);
                self.controls.details.text(&copy::removal_warning(
                    choices.len(),
                    android,
                    settings,
                ));
                return;
            }
            None => {}
        }
        let app = self
            .review
            .as_ref()
            .map(|review| &review.app)
            .or_else(|| self.selected());
        if let Some(app) = app {
            self.controls.app_name.text(&app.name);
            let details = [copy::app_type(app), &app.version, &app.publisher]
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join("  |  ");
            self.controls.details.text(&details);
            self.controls
                .uninstall
                .text(if app.uninstaller == Uninstaller::Settings {
                    copy::UNINSTALL_SETTINGS
                } else {
                    copy::UNINSTALL
                });
        } else {
            self.controls.app_name.text(copy::APP_PROMPT);
            self.controls.details.text(copy::PICK_APP);
            self.controls.uninstall.text(copy::UNINSTALL);
        }
    }

    fn actions(&self) {
        let idle = self.work.is_none() && self.pending.is_none();
        let browsing = idle && self.review.is_none();
        self.controls.apps.enable(browsing);
        self.controls.search.enable(browsing);
        self.controls.clear.enable(browsing);
        for control in self.controls.filters {
            control.enable(browsing);
        }
        self.controls
            .uninstall
            .enable(browsing && self.selected().is_some());
        self.controls.refresh.enable(browsing);
        self.controls.settings.enable(idle);
        let reviewing = idle && self.review.is_some();
        let has_candidates = reviewing
            && self
                .review
                .as_ref()
                .is_some_and(|review| !review.candidates.is_empty());
        self.controls
            .clean
            .enable(has_candidates && self.checked_indices().next().is_some());
        self.controls
            .leftovers
            .enable(has_candidates || (browsing && !self.preview_items.is_empty()));
        self.controls.done.enable(reviewing);
    }

    fn uninstall(&mut self) {
        if self.review.is_some() || self.work.is_some() || self.pending.is_some() {
            return;
        }
        let Some(app) = self.selected().cloned() else {
            return;
        };
        if app.uninstaller == Uninstaller::Settings {
            self.settings();
            return;
        }
        self.ask(Pending::Uninstall(Box::new(app)));
    }

    fn perform_uninstall(&mut self, app: Box<App>) {
        self.preview_worker = None;
        self.preview_loading = false;
        self.start_work(copy::UNINSTALLING, move || {
            let plan = Plan::capture(&app);
            let result = inventory::uninstall(&app);
            let review = (app.classic() && matches!(result, Ok(UninstallResult::Removed)))
                .then(|| plan.remaining(&app));
            Work::Uninstalled {
                app,
                result,
                review,
            }
        });
    }

    fn uninstalled(
        &mut self,
        app: &App,
        result: io::Result<UninstallResult>,
        review: Option<io::Result<Vec<Candidate>>>,
    ) {
        match result {
            Ok(result) => {
                if result == UninstallResult::Removed {
                    self.apps.retain(|row| row.id != app.id);
                    self.icons.remove(&app.id);
                    self.populate_apps();
                }
                self.controls.status.text(&copy::uninstall_result(result));
            }
            Err(error) => self.show_error(&error),
        }
        match review {
            Some(Ok(candidates)) => {
                self.review = Some(Review {
                    app: app.clone(),
                    candidates,
                });
                self.render_panel();
                self.details();
                self.actions();
                if self
                    .review
                    .as_ref()
                    .is_some_and(|review| !review.candidates.is_empty())
                {
                    self.controls.leftovers.focus();
                } else {
                    self.controls.done.focus();
                }
            }
            Some(Err(error)) => message(self.window, copy::ERROR, &error.to_string()),
            None => {}
        }
    }

    fn render_panel(&mut self) {
        self.controls.leftovers.send(0x1000 + 9, 0, 0);
        if let Some(review) = &mut self.review {
            self.controls.review_label.text(copy::REVIEW);
            self.controls.leftovers.send(0x1000 + 54, 0x0004, 0x0004);
            self.controls.clean.show(true);
            self.controls.done.show(true);
            let mut index = 0;
            review.candidates.retain(|candidate| {
                let path = candidate.location();
                let added = add_checked_row(
                    self.controls.leftovers,
                    index,
                    copy::category(candidate.kind()),
                    &path,
                );
                index += usize::from(added);
                added
            });
            let has_rows = !review.candidates.is_empty();
            self.controls.leftovers.show(has_rows);
            self.controls.review_help.show(has_rows);
            self.controls.empty_title.show(!has_rows);
            self.controls.empty_help.show(!has_rows);
            self.controls.empty_title.text(copy::REVIEW_EMPTY_TITLE);
            self.controls.empty_help.text(copy::NO_LEFTOVERS);
            self.update_cleanup_selection();
            self.layout();
            return;
        }
        self.controls.review_label.text(copy::PREVIEW_TITLE);
        self.controls.leftovers.send(0x1000 + 54, 0x0004, 0);
        self.controls.clean.show(false);
        self.controls.done.show(false);
        let mut index = 0;
        for item in &self.preview_items {
            if add_checked_row(
                self.controls.leftovers,
                index,
                copy::category(item.kind),
                &item.location,
            ) {
                index += 1;
            }
        }
        let has_rows = index > 0;
        self.controls.leftovers.show(has_rows);
        self.controls.review_help.show(has_rows);
        self.controls.empty_title.show(!has_rows);
        self.controls.empty_help.show(!has_rows);
        if has_rows {
            self.controls.review_help.text(copy::PREVIEW_HELP);
        } else {
            let (title, help) = if self.preview_loading {
                (copy::PREVIEW_LOADING_TITLE, copy::PREVIEW_LOADING_HELP)
            } else if let Some(app) = self.selected() {
                if !app.classic() {
                    (copy::PREVIEW_STORE_TITLE, copy::PREVIEW_STORE_HELP)
                } else {
                    (copy::PREVIEW_NONE_TITLE, copy::PREVIEW_NONE_HELP)
                }
            } else {
                (copy::REVIEW_WAIT_TITLE, copy::REVIEW_WAIT_HELP)
            };
            self.controls.empty_title.text(title);
            self.controls.empty_help.text(help);
        }
        self.layout();
    }

    fn checked_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let count = self
            .review
            .as_ref()
            .map_or(0, |review| review.candidates.len());
        (0..count)
            .filter(|index| self.controls.leftovers.send(0x1000 + 44, *index, 0xf000) == 0x2000)
    }

    fn update_cleanup_selection(&self) {
        let Some(review) = &self.review else { return };
        let checked = self.checked_indices().count();
        if checked == 0 {
            self.controls.review_help.text(copy::REMAINING);
            self.controls.clean.text(copy::CLEAN);
        } else {
            self.controls
                .review_help
                .text(&copy::selected_count(checked, review.candidates.len()));
            self.controls.clean.text(&copy::cleanup_button(checked));
        }
        self.actions();
    }

    fn cleanup(&mut self) {
        if self.work.is_some() || self.pending.is_some() {
            return;
        }
        let Some(review) = &self.review else { return };
        let choices: Vec<_> = self
            .checked_indices()
            .map(|index| review.candidates[index].clone())
            .collect();
        if choices.is_empty() {
            self.controls.status.text(copy::SELECT_ITEMS);
            return;
        }
        self.ask(Pending::Cleanup {
            app: Box::new(review.app.clone()),
            choices,
        });
    }

    fn ask(&mut self, pending: Pending) {
        self.pending = Some(pending);
        self.details();
        self.actions();
        self.motion.reveal();
        self.set_motion();
        self.controls.cancel.focus();
    }

    fn answer(&mut self, proceed: bool) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.details();
        self.actions();
        self.motion.reveal();
        self.set_motion();
        if !proceed {
            match pending {
                Pending::Uninstall(_) => self.controls.uninstall.focus(),
                Pending::Cleanup { .. } => self.controls.clean.focus(),
            }
            return;
        }
        match pending {
            Pending::Uninstall(app) => self.perform_uninstall(app),
            Pending::Cleanup { app, choices } => self.perform_cleanup(app, choices),
        }
    }

    fn perform_cleanup(&mut self, app: Box<App>, choices: Vec<Candidate>) {
        let attempted = choices.len();
        let owner = self.window as usize;
        self.start_work(copy::CLEANING, move || Work::Cleaned {
            attempted,
            result: cleanup::recycle_selected(&app, choices, owner),
        });
    }

    fn cleaned(&mut self, attempted: usize, result: io::Result<CleanupResult>) {
        let result = match result {
            Ok(result) => result,
            Err(error) => return self.show_error(&error),
        };
        let status = copy::cleanup_result(
            result.removed.len(),
            result.failures.len(),
            attempted.saturating_sub(result.removed.len() + result.failures.len()),
        );
        self.controls.status.text(&status);
        if let Some(review) = &mut self.review {
            review
                .candidates
                .retain(|candidate| !result.removed.contains(candidate.location().as_ref()));
            self.render_panel();
        }
        if !result.failures.is_empty() {
            let details: Vec<_> = result
                .failures
                .iter()
                .take(5)
                .map(|(path, error)| format!("{path}\n{error}"))
                .collect();
            message(
                self.window,
                copy::ERROR,
                &format!("{status}\n\n{}", details.join("\n\n")),
            );
        }
        if !result.backups.is_empty() {
            let paths: Vec<_> = result
                .backups
                .iter()
                .map(|path| path.to_string_lossy())
                .collect();
            message(self.window, copy::BACKUPS, &paths.join("\n"));
        }
    }

    fn finish_review(&mut self) {
        if self.work.is_none() {
            self.review = None;
            self.preview_app = None;
            self.preview_items.clear();
            self.controls.clean.text(copy::CLEAN);
            self.render_panel();
            self.details();
            self.request_preview();
            self.actions();
            self.controls.search.focus();
        }
    }

    fn settings(&mut self) {
        self.start_work("", || Work::Settings(shell::open_settings()));
    }

    fn show_error(&self, error: &io::Error) {
        self.controls.status.text(copy::ERROR);
        message(self.window, copy::ERROR, &error.to_string());
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

unsafe extern "system" fn window_procedure(window: Handle, msg: u32, w: usize, l: isize) -> isize {
    if msg == DESTROY {
        // The message loop owns the thread state until all child windows are destroyed.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    let handled = STATE.with(|state| {
        // Native controls can synchronously notify their parent during layout or updates.
        let Ok(mut state) = state.try_borrow_mut() else {
            return None;
        };
        let state = state.as_mut()?;
        match msg {
            SIZE => state.layout(),
            PAINT => {
                let has_rows = if let Some(review) = &state.review {
                    !review.candidates.is_empty()
                } else {
                    !state.preview_items.is_empty()
                };
                state
                    .appearance()
                    .paint(window, &state.motion, has_rows, state.review.is_some());
            }
            ERASE => return Some(1),
            DRAW_ITEM if l != 0 => {
                state.draw_item(unsafe { &*(l as *const DrawItem) });
                return Some(1);
            }
            COLOR_EDIT | COLOR_STATIC if l as Handle == state.controls.search.0 => {
                state
                    .theme
                    .control_colors(w as Handle, state.theme.text, state.theme.field);
                return Some(state.theme.field_brush as isize);
            }
            COLOR_LIST => {
                state
                    .theme
                    .control_colors(w as Handle, state.theme.text, state.theme.rail);
                return Some(state.theme.rail_brush as isize);
            }
            SETTINGS_CHANGED => state.theme_changed(),
            NOTIFY if l != 0 => {
                let notification = unsafe { &*(l as *const Notification) };
                if notification.control == state.controls.leftovers.0
                    && notification.code == LIST_ITEM_CHANGED
                {
                    state.update_cleanup_selection();
                }
            }
            MIN_MAX if l != 0 => {
                let limits = unsafe { &mut *(l as *mut MinMax) };
                limits.min_track.x = 850 * state.dpi / 96;
                limits.min_track.y = 650 * state.dpi / 96;
            }
            TIMER if w == WORK_TIMER => {
                state.poll();
                state.poll_icons();
                state.poll_preview();
            }
            TIMER if w == FRAME_TIMER => state.frame(),
            TIMER if w == HOVER_TIMER => state.hover(),
            CLOSE if state.work.is_some() => state.controls.status.text(copy::BUSY_CLOSE),
            COMMAND => match (w as u16, (w >> 16) as u16) {
                (SEARCH_ID, EDIT_CHANGED) => {
                    state.populate_apps();
                    state.actions();
                }
                (APPS_ID, LIST_CHANGED) => {
                    state.details();
                    state.request_preview();
                    state.motion.reveal();
                    state.set_motion();
                    state.actions();
                }
                (ALL_ID, BUTTON_CLICKED) => state.filter(Filter::All),
                (DESKTOP_ID, BUTTON_CLICKED) => state.filter(Filter::Desktop),
                (STORE_ID, BUTTON_CLICKED) => state.filter(Filter::Store),
                (CLEAR_ID, BUTTON_CLICKED) => {
                    state.controls.search.text("");
                    state.populate_apps();
                    state.actions();
                    state.controls.search.focus();
                }
                (REFRESH_ID, BUTTON_CLICKED) => state.refresh(),
                (SETTINGS_ID, BUTTON_CLICKED) => state.settings(),
                (UNINSTALL_ID, BUTTON_CLICKED) => state.uninstall(),
                (CLEAN_ID, BUTTON_CLICKED) => state.cleanup(),
                (DONE_ID, BUTTON_CLICKED) => state.finish_review(),
                (CONFIRM_ID, BUTTON_CLICKED) => state.answer(true),
                (CANCEL_ID, BUTTON_CLICKED) => state.answer(false),
                (SEARCH_SHORTCUT, BUTTON_CLICKED)
                    if state.work.is_none()
                        && state.review.is_none()
                        && state.pending.is_none() =>
                {
                    state.controls.search.focus();
                    state.controls.search.send(0x00b1, 0, -1);
                }
                _ => return None,
            },
            _ => return None,
        }
        Some(0)
    });
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, msg, w, l) })
}

pub fn run() {
    if let Err(error) = open() {
        message(null_mut(), copy::STARTUP_FAILED, &error.to_string());
    }
}

fn open() -> io::Result<()> {
    let (window, dpi) = create_window(copy::TITLE, "WindowsCleanMainWindow", window_procedure)?;
    let fonts = Fonts::new(dpi);
    let theme = Theme::system();
    theme.apply_caption(window);
    let controls = match Controls::new(window, &fonts, &theme, dpi) {
        Ok(controls) => controls,
        Err(error) => {
            unsafe { DestroyWindow(window) };
            return Err(error);
        }
    };
    if unsafe { SetTimer(window, WORK_TIMER, 80, null_mut()) } == 0
        || unsafe { SetTimer(window, HOVER_TIMER, 45, null_mut()) } == 0
    {
        unsafe { DestroyWindow(window) };
        return Err(io::Error::last_os_error());
    }
    let mut state = State {
        window,
        dpi,
        controls,
        fonts,
        theme,
        motion: Motion::default(),
        filter: Filter::All,
        hovered: null_mut(),
        previous_hovered: null_mut(),
        brand: icons::brand(48 * dpi / 96),
        fallback_icons: FallbackIcons::new(icon_size(dpi)),
        apps: Vec::new(),
        icons: HashMap::new(),
        icon_worker: None,
        filtered: Vec::new(),
        preview_app: None,
        preview_items: Vec::new(),
        preview_loading: false,
        preview_worker: None,
        review: None,
        pending: None,
        work: None,
    };
    state.layout();
    state.render_panel();
    state.details();
    state.controls.search_empty.show(false);
    state.controls.clear.show(false);
    state.refresh();
    STATE.with(|storage| *storage.borrow_mut() = Some(state));
    event_loop(window, SEARCH_SHORTCUT, REFRESH_ID, CANCEL_ID);
    STATE.with(|storage| drop(storage.borrow_mut().take()));
    Ok(())
}
