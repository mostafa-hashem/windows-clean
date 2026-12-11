use std::io;

use super::glass::{Canvas, Color, InvalidateRect, Motion, Rect, Theme, mix};
use super::native::*;
use crate::inventory::App;
use crate::strings as copy;
use crate::win::{Handle, icons, wide};

pub const SEARCH_ID: u16 = 101;
pub const APPS_ID: u16 = 102;
pub const REFRESH_ID: u16 = 103;
pub const SETTINGS_ID: u16 = 104;
pub const UNINSTALL_ID: u16 = 105;
pub const CLEAN_ID: u16 = 106;
pub const DONE_ID: u16 = 107;
pub const ALL_ID: u16 = 108;
pub const DESKTOP_ID: u16 = 109;
pub const STORE_ID: u16 = 110;
pub const LEFTOVERS_ID: u16 = 111;
pub const CLEAR_ID: u16 = 112;
pub const CONFIRM_ID: u16 = 113;
pub const CANCEL_ID: u16 = 114;
const TITLE_ID: u16 = 201;
const APPS_LABEL_ID: u16 = 202;
const COUNT_ID: u16 = 203;
const NAME_ID: u16 = 204;
const DETAILS_ID: u16 = 205;
const REVIEW_ID: u16 = 206;
const REVIEW_HELP_ID: u16 = 207;
const STATUS_ID: u16 = 208;
const EMPTY_TITLE_ID: u16 = 209;
const EMPTY_HELP_ID: u16 = 210;
const SEARCH_EMPTY_ID: u16 = 211;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Desktop,
    Store,
}

impl Filter {
    pub fn includes(self, app: &App) -> bool {
        match self {
            Self::All => true,
            Self::Desktop => app.classic(),
            Self::Store => !app.classic(),
        }
    }

    pub fn control(self) -> u16 {
        match self {
            Self::All => ALL_ID,
            Self::Desktop => DESKTOP_ID,
            Self::Store => STORE_ID,
        }
    }
}

pub struct Fonts {
    pub body: Handle,
    pub small: Handle,
    pub heading: Handle,
    pub app_title: Handle,
    pub brand: Handle,
}

impl Fonts {
    pub fn new(dpi: i32) -> Self {
        Self {
            body: font(dpi, 11, 400),
            small: font(dpi, 10, 400),
            heading: font(dpi, 13, 600),
            app_title: font(dpi, 25, 600),
            brand: font(dpi, 20, 600),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [
            self.body,
            self.small,
            self.heading,
            self.app_title,
            self.brand,
        ] {
            unsafe { DeleteObject(font) };
        }
    }
}

#[derive(Clone, Copy)]
pub struct Layout {
    dpi: i32,
    pub canvas: Rect,
    pub rail: Rect,
    pub hero: Rect,
    pub review: Rect,
    pub header: Rect,
}

impl Layout {
    pub fn new(width: i32, height: i32, dpi: i32) -> Self {
        let s = |v| v * dpi / 96;
        let margin = s(26);
        let gap = s(16);
        let left_width = (width * 30 / 100).clamp(s(284), s(410));
        let left_top = s(84);
        let bottom = height - s(24);
        let right = margin + left_width + gap;
        let right_width = width - right - margin;
        let review_top = left_top + s(176) + gap;
        Self {
            dpi,
            canvas: Rect::new(0, 0, width, height),
            rail: Rect::new(margin, left_top, left_width, bottom - left_top),
            hero: Rect::new(right, left_top, right_width, s(176)),
            review: Rect::new(right, review_top, right_width, bottom - review_top),
            header: Rect::new(margin, 0, width - margin * 2, s(84)),
        }
    }

    fn s(self, number: i32) -> i32 {
        number * self.dpi / 96
    }

    fn safe_area(self, card: Rect, x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect::new(
            card.left + self.s(x),
            card.top + self.s(y),
            width,
            self.s(height),
        )
    }
}

pub struct Controls {
    title: Control,
    apps_label: Control,
    pub search: Control,
    pub apps: Control,
    pub count: Control,
    pub refresh: Control,
    pub settings: Control,
    pub app_name: Control,
    pub details: Control,
    pub uninstall: Control,
    pub review_label: Control,
    pub review_help: Control,
    pub leftovers: Control,
    pub clean: Control,
    pub done: Control,
    pub status: Control,
    pub clear: Control,
    pub confirm: Control,
    pub cancel: Control,
    pub filters: [Control; 3],
    pub empty_title: Control,
    pub empty_help: Control,
    pub search_empty: Control,
}

impl Controls {
    pub fn new(window: Handle, fonts: &Fonts, theme: &Theme, dpi: i32) -> io::Result<Self> {
        let create = |class, text, style, id, font: Handle| {
            let control = Control::new(window, class, text, style, 0, id)?;
            control.send(FONT, font as usize, 1);
            Ok::<_, io::Error>(control)
        };
        let label = |text, id| create("Static", text, 0x000d, id, fonts.body);
        let button = |text, id| create("Button", text, TAB | 0x000b, id, fonts.body);
        let title = label(copy::TITLE, TITLE_ID)?;
        let apps_label = label(copy::INSTALLED, APPS_LABEL_ID)?;
        let search = create("Edit", "", TAB | 0x0080, SEARCH_ID, fonts.body)?;
        search.send(0x1501, 1, wide(copy::SEARCH).as_ptr() as isize);
        search.send(0x00d3, 3, ((8_u32 << 16) | 8) as isize);
        let clear = button(copy::CLEAR_SEARCH, CLEAR_ID)?;
        let filters = [
            button(copy::ALL, ALL_ID)?,
            button(copy::DESKTOP, DESKTOP_ID)?,
            button(copy::STORE, STORE_ID)?,
        ];
        let apps = create(
            "ListBox",
            "",
            TAB | SCROLL_Y | LIST_NOTIFY | 0x0150,
            APPS_ID,
            fonts.body,
        )?;
        apps.send(0x01a0, 0, (56 * dpi / 96) as isize);
        let search_empty = label(copy::NO_APPS, SEARCH_EMPTY_ID)?;
        let refresh = button(copy::REFRESH, REFRESH_ID)?;
        let settings = button(copy::SETTINGS, SETTINGS_ID)?;
        let app_name = label(copy::APP_PROMPT, NAME_ID)?;
        let details = label(copy::PICK_APP, DETAILS_ID)?;
        let uninstall = button(copy::UNINSTALL, UNINSTALL_ID)?;
        let review_label = label(copy::REVIEW, REVIEW_ID)?;
        let review_help = label(copy::REVIEW_PENDING, REVIEW_HELP_ID)?;
        let leftovers = create(
            "SysListView32",
            "",
            TAB | 1 | 4 | 8,
            LEFTOVERS_ID,
            fonts.body,
        )?;
        leftovers.send(0x1000 + 54, 0, 0x1_0024);
        add_column(leftovers, 0, 200, copy::CATEGORY);
        add_column(leftovers, 1, 450, copy::LOCATION);
        let empty_title = label(copy::REVIEW_WAIT_TITLE, EMPTY_TITLE_ID)?;
        let empty_help = label(copy::REVIEW_PENDING, EMPTY_HELP_ID)?;
        let result = Self {
            title,
            apps_label,
            search,
            apps,
            count: label("", COUNT_ID)?,
            refresh,
            settings,
            app_name,
            details,
            uninstall,
            review_label,
            review_help,
            leftovers,
            clean: button(copy::CLEAN, CLEAN_ID)?,
            done: button(copy::DONE, DONE_ID)?,
            status: label("", STATUS_ID)?,
            clear,
            confirm: button(copy::CONFIRM, CONFIRM_ID)?,
            cancel: button(copy::CANCEL, CANCEL_ID)?,
            filters,
            empty_title,
            empty_help,
            search_empty,
        };
        result.apply_theme(theme);
        Ok(result)
    }

    pub fn apply_theme(&self, theme: &Theme) {
        self.apps.dark_scrollbar(!theme.contrast);
        self.leftovers.dark_scrollbar(!theme.contrast);
        self.leftovers.send(0x1000 + 1, 0, theme.surface as isize);
        self.leftovers.send(0x1000 + 36, 0, theme.text as isize);
        self.leftovers.send(0x1000 + 38, 0, theme.surface as isize);
    }

    pub fn layout(&self, layout: Layout, reviewing: bool) {
        let Layout {
            rail,
            hero,
            review,
            header,
            ..
        } = layout;
        let s = |v| layout.s(v);
        let place = |control: Control, area: Rect| {
            control.place(area.left, area.top, area.width(), area.height())
        };
        let inside = |card, x, y, width, height| layout.safe_area(card, x, y, width, height);
        place(self.title, Rect::new(s(82), s(12), s(210), s(50)));
        place(
            self.settings,
            Rect::new(header.right - s(157), s(18), s(157), s(40)),
        );
        let status_left = s(304);
        let status_width = (header.right - s(173) - status_left).max(s(60));
        place(
            self.status,
            Rect::new(status_left, s(22), status_width, s(30)),
        );
        place(
            self.apps_label,
            inside(rail, 18, 13, rail.width() - s(84), 31),
        );
        place(
            self.count,
            Rect::new(rail.right - s(83), rail.top + s(18), s(65), s(21)),
        );
        place(self.search, inside(rail, 24, 62, rail.width() - s(102), 22));
        place(
            self.clear,
            Rect::new(rail.right - s(70), rail.top + s(56), s(48), s(32)),
        );
        let tab_width = (rail.width() - s(44)) / 3;
        for (index, control) in self.filters.iter().enumerate() {
            place(
                *control,
                Rect::new(
                    rail.left + s(16) + index as i32 * (tab_width + s(6)),
                    rail.top + s(102),
                    tab_width,
                    s(36),
                ),
            );
        }
        let list_top = rail.top + s(148);
        place(
            self.apps,
            Rect::new(
                rail.left + s(9),
                list_top,
                rail.width() - s(18),
                rail.bottom - list_top - s(60),
            ),
        );
        place(
            self.search_empty,
            Rect::new(
                rail.left + s(25),
                list_top + s(10),
                rail.width() - s(50),
                s(38),
            ),
        );
        place(
            self.refresh,
            Rect::new(
                rail.left + s(16),
                rail.bottom - s(52),
                rail.width() - s(32),
                s(38),
            ),
        );
        let hero_width = hero.width() - s(48);
        place(self.app_name, inside(hero, 24, 18, hero_width, 45));
        place(self.details, inside(hero, 25, 65, hero_width, 50));
        place(self.uninstall, inside(hero, 24, 122, s(190), 38));
        place(self.confirm, inside(hero, 24, 122, s(190), 38));
        place(self.cancel, inside(hero, 222, 122, s(96), 38));
        place(
            self.review_label,
            inside(review, 24, 14, review.width() - s(48), 30),
        );
        place(
            self.review_help,
            inside(review, 24, 48, review.width() - s(48), 24),
        );
        let bottom_pad = if reviewing { s(62) } else { s(20) };
        let middle = review.top + s(60) + (review.height() - s(60) - bottom_pad) / 2;
        place(
            self.empty_title,
            Rect::new(
                review.left + s(24),
                middle + s(22),
                review.width() - s(48),
                s(28),
            ),
        );
        place(
            self.empty_help,
            Rect::new(
                review.left + s(28),
                middle + s(54),
                review.width() - s(56),
                s(25),
            ),
        );
        let list_height = (review.height() - s(83) - bottom_pad).max(s(60));
        place(
            self.leftovers,
            Rect::new(
                review.left + s(22),
                review.top + s(83),
                review.width() - s(44),
                list_height,
            ),
        );
        self.leftovers.send(0x1000 + 30, 0, s(186) as isize);
        self.leftovers.send(
            0x1000 + 30,
            1,
            (review.width() - s(253)).max(s(200)) as isize,
        );
        place(
            self.clean,
            Rect::new(review.right - s(200), review.bottom - s(52), s(178), s(38)),
        );
        place(
            self.done,
            Rect::new(review.right - s(304), review.bottom - s(52), s(96), s(38)),
        );
        self.apps.hide_horizontal_bar();
    }

    pub fn invalidate_buttons(&self, before: Handle, after: Handle) {
        for button in self.buttons() {
            if button.0 == before || button.0 == after {
                unsafe { InvalidateRect(button.0, std::ptr::null(), 0) };
            }
        }
    }

    pub fn known_button(&self, window: Handle) -> Handle {
        if self.buttons().iter().any(|button| button.0 == window) {
            window
        } else {
            std::ptr::null_mut()
        }
    }

    fn buttons(&self) -> [Control; 11] {
        [
            self.refresh,
            self.settings,
            self.uninstall,
            self.clean,
            self.done,
            self.clear,
            self.confirm,
            self.cancel,
            self.filters[0],
            self.filters[1],
            self.filters[2],
        ]
    }
}

pub struct Appearance<'a> {
    pub theme: &'a Theme,
    pub fonts: &'a Fonts,
    pub layout: Layout,
    pub filter: Filter,
    pub hovered: Handle,
    pub previous_hovered: Handle,
    pub brand: Handle,
}

impl Appearance<'_> {
    fn hero_colors(&self) -> (Color, Color) {
        let t = self.theme;
        (mix(t.surface, t.glow, 0.50), t.surface)
    }

    pub fn paint(&self, window: Handle, motion: &Motion, has_rows: bool, reviewing: bool) {
        let Layout {
            canvas,
            rail,
            hero,
            review,
            header,
            ..
        } = self.layout;
        let s = |v| self.layout.s(v);
        let t = self.theme;
        Canvas::paint(window, canvas.width(), canvas.height(), |c| {
            c.gradient(canvas, mix(t.background, t.glow, 0.64), t.background, true);
            c.glass(rail, s(22), t.border, t.rail, t.rail);
            let (hero_top, hero_bottom) = self.hero_colors();
            let reveal = motion.lift(t.motion_enabled);
            c.glass(
                hero,
                s(22),
                mix(t.border, t.accent, reveal * 0.55),
                mix(hero_top, t.accent, reveal * 0.12),
                hero_bottom,
            );
            c.glass(review, s(22), t.border, t.surface, t.surface);
            self.paint_brand(c);
            c.glass(
                Rect::new(
                    rail.left + s(16),
                    rail.top + s(50),
                    rail.width() - s(32),
                    s(44),
                ),
                s(13),
                t.border,
                t.field,
                t.field,
            );
            if !has_rows {
                let bottom_pad = if reviewing { s(62) } else { s(20) };
                let center = review.left + review.width() / 2;
                let middle = review.top + s(60) + (review.height() - s(60) - bottom_pad) / 2;
                let mark = Rect::new(center - s(25), middle - s(42), s(50), s(50));
                c.glass(mark, s(15), t.border, t.raised, t.surface);
                self.paint_checklist(c, mark);
            }
            if let Some(progress) = motion.progress(t.motion_enabled) {
                let left = s(304);
                let width = (header.right - s(173) - left).max(s(60));
                let rail = Rect::new(left, s(55), width, s(3));
                c.round(rail, s(2), t.border);
                let bar = (width / 3).max(1);
                c.round(
                    Rect::new(
                        rail.left + ((width - bar) as f32 * progress) as i32,
                        rail.top,
                        bar,
                        rail.height(),
                    ),
                    s(2),
                    t.accent,
                );
            }
        });
    }

    fn paint_brand(&self, canvas: Canvas) {
        let s = |v| self.layout.s(v);
        icons::draw(self.brand, canvas.0, s(25), s(13), s(48));
    }

    fn paint_checklist(&self, canvas: Canvas, box_: Rect) {
        let s = |v| self.layout.s(v);
        for y in [14, 23, 32] {
            canvas.round(
                Rect::new(box_.left + s(13), box_.top + s(y), s(4), s(4)),
                s(2),
                self.theme.accent,
            );
            canvas.round(
                Rect::new(box_.left + s(21), box_.top + s(y), s(16), s(3)),
                s(2),
                self.theme.muted,
            );
        }
    }

    pub fn draw_label(&self, item: &DrawItem, motion: &Motion) {
        let t = self.theme;
        let id = item.id as u16;
        let canvas = Canvas(item.dc);
        let main = matches!(
            id,
            TITLE_ID | NAME_ID | APPS_LABEL_ID | REVIEW_ID | EMPTY_TITLE_ID
        );
        let font = match id {
            TITLE_ID => self.fonts.brand,
            NAME_ID => self.fonts.app_title,
            APPS_LABEL_ID | REVIEW_ID | EMPTY_TITLE_ID => self.fonts.heading,
            COUNT_ID => self.fonts.small,
            _ => self.fonts.body,
        };
        let color = if main { t.text } else { t.muted };
        let backdrop = self.backdrop(id, item.bounds.height(), motion);
        canvas.gradient(item.bounds, backdrop.0, backdrop.1, true);
        let mut bounds = item.bounds;
        if matches!(id, NAME_ID | DETAILS_ID) {
            let offset = (self.layout.s(7) as f32 * motion.lift(t.motion_enabled)).round() as i32;
            bounds.left += offset;
        }
        let label = Control(item.control).read_text();
        if id == DETAILS_ID {
            canvas.description(bounds, &label, font, color);
        } else {
            canvas.text(
                bounds,
                &label,
                font,
                color,
                matches!(
                    id,
                    COUNT_ID | EMPTY_TITLE_ID | EMPTY_HELP_ID | SEARCH_EMPTY_ID
                ),
            );
        }
    }

    fn backdrop(&self, id: u16, height: i32, motion: &Motion) -> (Color, Color) {
        let t = self.theme;
        let s = |v| self.layout.s(v);
        let segment = |start, end, y: i32, total: i32| {
            let stop = |n| mix(start, end, (n as f32 / total.max(1) as f32).clamp(0.0, 1.0));
            (stop(y), stop(y + height))
        };
        match id {
            TITLE_ID | SETTINGS_ID | STATUS_ID => {
                let y = match id {
                    TITLE_ID => 12,
                    SETTINGS_ID => 18,
                    _ => 22,
                };
                segment(
                    mix(t.background, t.glow, 0.64),
                    t.background,
                    s(y),
                    self.layout.canvas.height(),
                )
            }
            NAME_ID | DETAILS_ID | UNINSTALL_ID | CONFIRM_ID | CANCEL_ID => {
                let (start, end) = self.hero_colors();
                let y = match id {
                    NAME_ID => 18,
                    DETAILS_ID => 65,
                    _ => 122,
                };
                segment(
                    mix(start, t.accent, motion.lift(t.motion_enabled) * 0.12),
                    end,
                    s(y),
                    self.layout.hero.height(),
                )
            }
            REVIEW_ID | REVIEW_HELP_ID | EMPTY_TITLE_ID | EMPTY_HELP_ID | CLEAN_ID | DONE_ID => {
                (t.surface, t.surface)
            }
            CLEAR_ID => (t.field, t.field),
            _ => (t.rail, t.rail),
        }
    }

    pub fn draw_button(&self, item: &DrawItem, motion: &Motion) {
        let t = self.theme;
        let canvas = Canvas(item.dc);
        let id = item.id as u16;
        let inactive = item.state & DISABLED != 0;
        let pressed = item.state & SELECTED != 0;
        let progress = motion.hover_progress(t.motion_enabled);
        let hot = if inactive {
            0.0
        } else if self.hovered == item.control {
            progress
        } else if self.previous_hovered == item.control {
            1.0 - progress
        } else {
            0.0
        };
        let focused = item.state & FOCUSED != 0;
        let active_filter = self.filter.control() == id;
        let destructive = matches!(id, UNINSTALL_ID | CLEAN_ID | CONFIRM_ID);
        let colors = self.backdrop(id, item.bounds.height(), motion);
        canvas.gradient(item.bounds, colors.0, colors.1, true);
        let base = if inactive {
            mix(t.surface, t.raised, 0.22)
        } else if active_filter {
            t.accent
        } else if destructive {
            mix(t.surface, t.danger, 0.21 + hot * 0.23)
        } else {
            mix(t.raised, t.accent, hot * 0.25)
        };
        let base = if pressed {
            mix(base, t.background, 0.24)
        } else {
            base
        };
        let rim = if inactive {
            mix(t.surface, t.border, 0.55)
        } else if focused || active_filter {
            t.accent
        } else if destructive {
            mix(t.border, t.danger, 0.55)
        } else {
            t.border
        };
        let color = if inactive {
            t.muted
        } else if active_filter {
            t.ink
        } else {
            t.text
        };
        let margin = self.layout.s(2).max(1);
        let area = item.bounds.inset(margin);
        let radius = if id == CLEAR_ID {
            self.layout.s(8)
        } else {
            self.layout.s(10)
        };
        canvas.glass(
            area,
            radius,
            mix(rim, t.accent, hot * 0.6),
            base,
            mix(base, t.background, if active_filter { 0.06 } else { 0.13 }),
        );
        if focused {
            canvas.glass(
                area.inset(self.layout.s(3)),
                radius.saturating_sub(3),
                t.accent,
                base,
                base,
            );
        }
        let title = Control(item.control).read_text();
        canvas.text(
            item.bounds.inset(margin + 2),
            &title.replace('&', ""),
            self.fonts.body,
            color,
            true,
        );
    }

    pub fn draw_app(&self, item: &DrawItem, app: Option<&App>, icon: Option<&icons::Icon>) {
        let t = self.theme;
        let canvas = Canvas(item.dc);
        let s = |v| self.layout.s(v);
        canvas.fill(item.bounds, t.rail);
        let Some(app) = app else { return };
        let selected = item.state & SELECTED != 0;
        let focused = item.state & FOCUSED != 0;
        let card = item.bounds.inset(s(4));
        if selected || focused {
            let rim = if focused { t.accent } else { t.border };
            canvas.glass(card, s(13), rim, mix(t.raised, t.accent, 0.16), t.raised);
            canvas.round(
                Rect::new(
                    card.left + s(2),
                    card.top + s(11),
                    s(3),
                    card.height() - s(22),
                ),
                s(2),
                t.accent,
            );
        }
        let icon_rect = Rect::new(card.left + s(11), card.top + s(8), s(32), s(32));
        if let Some(icon) = icon {
            icons::draw(icon.raw(), canvas.0, icon_rect.left, icon_rect.top, s(32));
        } else {
            canvas.glass(icon_rect, s(9), t.border, t.raised, t.surface);
            let badge: String = app
                .name
                .chars()
                .find(|ch| ch.is_alphanumeric())
                .map(|ch| ch.to_uppercase().collect())
                .unwrap_or_else(|| "A".to_owned());
            canvas.text(icon_rect, &badge, self.fonts.heading, t.accent, true);
        }
        let label = Rect::new(
            card.left + s(55),
            card.top + s(3),
            card.width() - s(64),
            s(22),
        );
        canvas.text(label, &app.name, self.fonts.body, t.text, false);
        canvas.text(
            Rect::new(label.left, label.bottom, label.width(), s(17)),
            copy::app_type(app),
            self.fonts.small,
            t.muted,
            false,
        );
    }
}
