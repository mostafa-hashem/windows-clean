use crate::cleanup::Kind;
use crate::inventory::{App, UninstallResult, Uninstaller};

pub const TITLE: &str = "Windows Clean";
pub const INSTALLED: &str = "Installed apps";
pub const SEARCH: &str = "Search installed apps";
pub const CLEAR_SEARCH: &str = "Clear";
pub const ALL: &str = "All apps";
pub const DESKTOP: &str = "Desktop";
pub const STORE: &str = "Store";
pub const NO_APPS: &str = "No matching apps";
pub const REFRESH: &str = "&Refresh";
pub const SETTINGS: &str = "Windows &Settings";
pub const APP_PROMPT: &str = "Select an app";
pub const PICK_APP: &str = "Choose an app from the list to see its version and removal options.";
pub const UNINSTALL: &str = "&Uninstall app";
pub const UNINSTALL_SETTINGS: &str = "Open Windows &Settings";
pub const CLEAN: &str = "Remove &selected";
pub const DONE: &str = "&Finish";
pub const CANCEL: &str = "&Cancel";
pub const CONFIRM: &str = "Confirm &removal";
pub const REVIEW: &str = "Review leftovers";
pub const REVIEW_PENDING: &str = "You choose which files and settings to keep.";
pub const REVIEW_WAIT_TITLE: &str = "Select an app to inspect";
pub const REVIEW_WAIT_HELP: &str = "Pick an app from the list to view its detected folders and settings, or uninstall it to clean leftovers.";
pub const PREVIEW_TITLE: &str = "Detected files and leftovers";
pub const PREVIEW_HELP: &str = "Detected locations for this app. After uninstall, anything left behind appears here for optional removal.";
pub const PREVIEW_LOADING_TITLE: &str = "Checking app locations…";
pub const PREVIEW_LOADING_HELP: &str =
    "Scanning known install folders, app data, shortcuts, and user settings.";
pub const PREVIEW_NONE_TITLE: &str = "No tracked locations detected";
pub const PREVIEW_NONE_HELP: &str = "No standalone app folders or user settings were found. Any leftovers will still be checked after uninstall.";
pub const PREVIEW_STORE_TITLE: &str = "Managed by Windows";
pub const PREVIEW_STORE_HELP: &str = "Microsoft Store apps are removed together with their app data by Windows, so leftover cleanup is not needed.";
pub const REVIEW_EMPTY_TITLE: &str = "No leftovers found";
pub const REMAINING: &str = "Choose any remaining items you want to remove.";
pub const NO_LEFTOVERS: &str = "No eligible leftovers were found in the checked locations.";
pub const CATEGORY: &str = "Category";
pub const LOCATION: &str = "Location";
pub const LOADING: &str = "Reading installed apps…";
pub const UNINSTALLING: &str = "Waiting for Windows or the app's uninstaller…";
pub const CLEANING: &str = "Removing selected leftovers…";
pub const SELECT_ITEMS: &str = "Check the items you want to remove first.";
pub const ERROR: &str = "Action could not be completed";
pub const CONFIRM_UNINSTALL: &str = "Uninstall this app?";
pub const CONFIRM_CLEANUP: &str = "Remove selected leftovers?";
pub const BUSY_CLOSE: &str =
    "Wait for the current operation to finish before closing Windows Clean.";
pub const BACKUPS: &str = "Registry backups";
pub const WORKER_STOPPED: &str =
    "The background operation ended early. Refresh to review the current state.";
pub const STARTUP_FAILED: &str = "Windows could not open the application window.";
pub const INVENTORY_PARTIAL: &str = "Some installed apps could not be listed.";

pub fn app_type(app: &App) -> &'static str {
    match app.uninstaller {
        Uninstaller::Msi(_) => "Windows Installer",
        Uninstaller::Package => "Microsoft Store / MSIX",
        Uninstaller::Executable { .. } => "Desktop app",
        Uninstaller::Settings => "Removal through Windows Settings",
    }
}

pub fn category(kind: Kind) -> &'static str {
    match kind {
        Kind::Cache => "Cache",
        Kind::InstalledFiles => "Installed files",
        Kind::AndroidData => "BlueStacks apps and instances",
        Kind::AppData => "App data",
        Kind::Shortcut => "Shortcut",
        Kind::RegistrySettings => "Registry settings",
    }
}

pub fn apps_count(shown: usize, total: usize) -> String {
    if shown == total {
        total.to_string()
    } else {
        format!("{shown} / {total}")
    }
}

pub fn selected_count(selected: usize, total: usize) -> String {
    format!("{selected} of {total} items selected")
}

pub fn cleanup_button(selected: usize) -> String {
    format!("Remove &selected ({selected})")
}

pub fn uninstall_warning(app: &App) -> String {
    let details = match app.uninstaller {
        Uninstaller::Package => {
            "Windows will remove this app and the data it manages for your account."
        }
        _ => "Its uninstaller may remove app data. You can review any leftovers separately.",
    };
    format!("{} will be uninstalled. {details}", app.name)
}

pub fn removal_warning(count: usize, has_android: bool, has_settings: bool) -> String {
    let android = if has_android {
        " This includes BlueStacks Android apps, instances, and local progress."
    } else {
        ""
    };
    let settings = if has_settings {
        " Registry settings are backed up first."
    } else {
        ""
    };
    format!(
        "{count} selected item(s). Files go to the Recycle Bin when supported.{android}{settings}"
    )
}

pub fn uninstall_result(result: UninstallResult) -> String {
    match result {
        UninstallResult::Removed => "Windows confirmed that the app was uninstalled.".to_owned(),
        UninstallResult::RestartRequired => {
            "The uninstaller requested a restart. Leftover cleanup was skipped.".to_owned()
        }
        UninstallResult::StillRegistered => {
            "Windows still lists the app. Leftover cleanup was skipped.".to_owned()
        }
        UninstallResult::Changed => {
            "The app registration changed. Refresh and select the app again.".to_owned()
        }
        UninstallResult::Exit(code) => {
            format!("The uninstaller returned exit code {code}. Leftover cleanup was skipped.")
        }
    }
}

pub fn cleanup_result(removed: usize, failed: usize, skipped: usize) -> String {
    format!("{removed} removed, {failed} failed, {skipped} skipped.")
}
