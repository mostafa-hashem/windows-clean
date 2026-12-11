mod settings;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Component, Path, PathBuf};

use crate::inventory::{App, Identity, classic_apps, is_local_path, registration_exists};
use crate::win::registry::{Hive, Key, View};
use crate::win::{GetDriveTypeW, Handle, shell, wide};
use settings::Settings;

const REPARSE_POINT: u32 = 0x0400;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const INSTALL_ROOTS: &[&crate::win::Guid] = &[
    &shell::PROGRAM_FILES,
    &shell::PROGRAM_FILES_X86,
    &shell::PROGRAMS_USER,
];
const DATA_ROOTS: &[&crate::win::Guid] = &[
    &shell::LOCAL_DATA,
    &shell::ROAMING_DATA,
    &shell::LOW_DATA,
    &shell::PROGRAM_DATA,
];
const SHORTCUT_ROOTS: &[(&crate::win::Guid, usize)] = &[
    (&shell::DESKTOP, 0),
    (&shell::PUBLIC_DESKTOP, 0),
    (&shell::START_MENU_APPS, 4),
    (&shell::COMMON_START_MENU_APPS, 4),
];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Cache,
    InstalledFiles,
    AndroidData,
    AppData,
    Shortcut,
    RegistrySettings,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewItem {
    pub kind: Kind,
    pub location: String,
}

#[derive(Clone, Debug)]
pub enum Candidate {
    File(FileCandidate),
    Settings(Settings),
}

impl Candidate {
    pub fn kind(&self) -> Kind {
        match self {
            Self::File(candidate) => candidate.kind,
            Self::Settings(_) => Kind::RegistrySettings,
        }
    }

    pub fn location(&self) -> Cow<'_, str> {
        match self {
            Self::File(candidate) => candidate.path.to_string_lossy(),
            Self::Settings(settings) => Cow::Owned(settings.display_path()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileCandidate {
    kind: Kind,
    path: PathBuf,
    identity: FileIdentity,
    shortcut_target: Option<PathBuf>,
}

pub struct Plan {
    roots: Vec<(Kind, PathBuf)>,
    shortcuts: Vec<FileCandidate>,
}

impl Plan {
    pub fn capture(app: &App) -> Self {
        let mut roots = Vec::new();
        if !app.classic() {
            return Self {
                roots,
                shortcuts: Vec::new(),
            };
        }
        let aliases = app_names(app);
        let publisher = safe_name(&app.publisher);
        for (folders, kind) in [
            (INSTALL_ROOTS, Kind::InstalledFiles),
            (DATA_ROOTS, Kind::AppData),
        ] {
            for base in folders
                .iter()
                .filter_map(|folder| shell::known_folder(folder))
            {
                for name in &aliases {
                    roots.push((kind, base.join(name)));
                    if let Some(publisher) =
                        publisher.filter(|vendor| !vendor.eq_ignore_ascii_case(name))
                    {
                        roots.push((kind, base.join(publisher).join(name)));
                    }
                }
            }
        }
        if let Some(location) = app.installation_hint()
            && location
                .file_name()
                .and_then(|leaf| leaf.to_str())
                .is_some_and(|leaf| aliases.iter().any(|name| leaf.eq_ignore_ascii_case(name)))
        {
            roots.push((Kind::InstalledFiles, location.to_path_buf()));
        }
        for base in bluestacks_roots(app) {
            roots.push((Kind::AndroidData, base));
        }
        // Prefer the BlueStacks-specific rule when a data path matches multiple rules.
        roots.sort_by_key(|(kind, _)| match kind {
            Kind::AndroidData => 0,
            Kind::AppData => 1,
            _ => 2,
        });
        let mut seen = HashSet::new();
        roots.retain(|(_, path)| is_local_path(path) && seen.insert(path_key(path)));
        let shortcuts = find_shortcuts(&roots);
        Self { roots, shortcuts }
    }

    pub fn remaining(&self, app: &App) -> io::Result<Vec<Candidate>> {
        let scope = Scope::after_uninstall(app)?;
        let mut candidates: Vec<_> = self
            .scan(&scope)?
            .into_iter()
            .map(Candidate::File)
            .collect();
        if !scope.shared_names {
            candidates.extend(Settings::scan(app).into_iter().map(Candidate::Settings));
        }
        Ok(candidates)
    }

    fn preview_items(&self, app: &App, scope: &Scope) -> io::Result<Vec<PreviewItem>> {
        let mut items: Vec<_> = self
            .scan(scope)?
            .into_iter()
            .map(|candidate| PreviewItem {
                kind: candidate.kind,
                location: candidate.path.to_string_lossy().into_owned(),
            })
            .collect();
        if !scope.shared_names {
            items.extend(Settings::scan(app).into_iter().map(|settings| PreviewItem {
                kind: Kind::RegistrySettings,
                location: settings.display_path(),
            }));
        }
        Ok(items)
    }

    fn scan(&self, scope: &Scope) -> io::Result<Vec<FileCandidate>> {
        let mut result: Vec<_> = self
            .shortcuts
            .iter()
            .filter(|item| scope.allowed_shortcut(item) && same_shortcut(item))
            .cloned()
            .collect();
        let mut seen = HashSet::new();
        let roots: Vec<_> = self.roots.iter().map(|(_, path)| path_key(path)).collect();
        for (kind, path) in &self.roots {
            if !scope.allowed(path) || !safe_metadata(path).is_ok_and(|metadata| metadata.is_dir())
            {
                continue;
            }
            let entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
            let key = path_key(path);
            let split = *kind == Kind::AndroidData
                || roots
                    .iter()
                    .any(|other| key != *other && under(other, &key))
                || entries
                    .iter()
                    .any(|entry| is_cache(&entry.file_name().to_string_lossy()));
            if !split {
                add_candidate(*kind, path.clone(), scope, &mut seen, &mut result)?;
                continue;
            }
            for entry in entries {
                let path = entry.path();
                let key = path_key(&path);
                if roots.iter().any(|other| under(other, &key)) {
                    continue;
                }
                let leaf = entry.file_name().to_string_lossy().to_ascii_lowercase();
                let category = if is_cache(&leaf) {
                    Kind::Cache
                } else if *kind == Kind::AndroidData {
                    match leaf.as_str() {
                        "engine" | "android" => Kind::AndroidData,
                        _ => Kind::AppData,
                    }
                } else {
                    *kind
                };
                add_candidate(category, path, scope, &mut seen, &mut result)?;
            }
        }
        result.sort_by_cached_key(|candidate| (candidate.kind, path_key(&candidate.path)));
        Ok(result)
    }
}

fn is_cache(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cache"
            | "caches"
            | "code cache"
            | "gpucache"
            | "shadercache"
            | "dawncache"
            | "dawngraphitecache"
            | "dawnwebgpucache"
    )
}

fn add_candidate(
    kind: Kind,
    path: PathBuf,
    scope: &Scope,
    seen: &mut HashSet<String>,
    result: &mut Vec<FileCandidate>,
) -> io::Result<()> {
    if scope.allowed(&path) && safe_metadata(&path).is_ok() && seen.insert(path_key(&path)) {
        let identity = FileIdentity::read(&path)?;
        result.push(FileCandidate {
            kind,
            path,
            identity,
            shortcut_target: None,
        });
    }
    Ok(())
}

fn find_shortcuts(roots: &[(Kind, PathBuf)]) -> Vec<FileCandidate> {
    let installed: Vec<_> = roots
        .iter()
        .filter(|(kind, path)| {
            *kind == Kind::InstalledFiles
                && safe_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        })
        .map(|(_, path)| path_key(path))
        .collect();
    let mut matches = Vec::new();
    if installed.is_empty() {
        return matches;
    }
    let mut seen = HashSet::new();
    let mut directories: Vec<_> = SHORTCUT_ROOTS
        .iter()
        .filter_map(|(id, depth)| shell::known_folder(id).map(|path| (path, *depth)))
        .collect();
    while let Some((folder, depth)) = directories.pop() {
        if safe_metadata(&folder).is_err() {
            continue;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.file_attributes() & REPARSE_POINT != 0 {
                continue;
            }
            if metadata.is_dir() && depth != 0 {
                directories.push((path, depth - 1));
            } else if metadata.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                && let Ok(Some(target)) = shell::shortcut_target(&path)
                && is_local_path(&target)
                && installed.iter().any(|root| under(&path_key(&target), root))
                && seen.insert(path_key(&path))
                && let Ok(identity) = FileIdentity::read(&path)
            {
                matches.push(FileCandidate {
                    kind: Kind::Shortcut,
                    path,
                    identity,
                    shortcut_target: Some(target),
                });
            }
        }
    }
    matches
}

fn same_shortcut(candidate: &FileCandidate) -> bool {
    safe_metadata(&candidate.path).is_ok_and(|meta| meta.is_file())
        && FileIdentity::read(&candidate.path).is_ok_and(|identity| identity == candidate.identity)
        && shell::shortcut_target(&candidate.path)
            .is_ok_and(|target| target == candidate.shortcut_target)
}

fn safe_name(value: &str) -> Option<&str> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    (value.chars().count() >= 3
        && value.chars().any(char::is_alphanumeric)
        && !value.contains(['\\', '/', ':', '<', '>', '"', '|', '*', '?'])
        && !value.chars().any(char::is_control)
        && !value.ends_with('.')
        && !matches!(
            lower.as_str(),
            "windows"
                | "windowsapps"
                | "microsoft"
                | "common files"
                | "packages"
                | "programs"
                | "programdata"
                | "program files"
                | "local"
                | "roaming"
                | "appdata"
                | "documents"
                | "desktop"
                | "download"
                | "downloads"
                | "shared"
                | "temp"
                | "tmp"
                | "cache"
                | "setup"
                | "installer"
                | "install"
                | "update"
                | "users"
        ))
    .then_some(value)
}

fn app_names(app: &App) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(name) = safe_name(&app.name) {
        names.push(name.to_owned());
    }
    if let Identity::Classic { key, .. } = &app.id
        && !key.starts_with('{')
        && let Some(name) = safe_name(key.strip_suffix("_is1").unwrap_or(key))
        && !names.iter().any(|other| other.eq_ignore_ascii_case(name))
    {
        names.push(name.to_owned());
    }
    names
}

fn bluestacks_roots(app: &App) -> Vec<PathBuf> {
    let Identity::Classic {
        hive: Hive::Machine,
        key,
        ..
    } = &app.id
    else {
        return Vec::new();
    };
    let profile = match key.to_ascii_lowercase().as_str() {
        "bluestacks_nxt" => "BlueStacks_nxt",
        "bluestacks" => "BlueStacks",
        _ => return Vec::new(),
    };
    if !app.name.to_ascii_lowercase().starts_with("bluestacks") {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if let Some(base) = shell::known_folder(&shell::PROGRAM_DATA) {
        paths.push(base.join(profile));
    }
    for view in [View::Native64, View::Wow32] {
        if let Ok(Some(settings)) = Key::open(Hive::Machine, view, &format!(r"Software\{profile}"))
        {
            for name in ["UserDefinedDir", "DataDir"] {
                let Some(path) = settings.string(name).map(PathBuf::from) else {
                    continue;
                };
                let path = if path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Engine"))
                {
                    path.parent().unwrap_or(&path).to_path_buf()
                } else {
                    path
                };
                let legacy = profile == "BlueStacks"
                    && path.join("Android").is_dir()
                    && path
                        .file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(profile));
                if safe_metadata(&path).is_ok()
                    && (legacy
                        || (path.join("bluestacks.conf").is_file() && path.join("Engine").is_dir()))
                {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

struct Scope {
    system: Vec<String>,
    roots: Vec<String>,
    other_apps: Vec<String>,
    profile_root: Option<String>,
    shortcut_roots: Vec<String>,
    shared_names: bool,
}

impl Scope {
    fn after_uninstall(app: &App) -> io::Result<Self> {
        Self::build(app, true)
    }

    fn for_preview(app: &App) -> io::Result<Self> {
        Self::build(app, false)
    }

    fn build(app: &App, require_uninstalled: bool) -> io::Result<Self> {
        if require_uninstalled && registration_exists(&app.id)? {
            return Err(io::Error::other(
                "The selected application is registered again",
            ));
        }
        let windows = shell::known_folder(&shell::WINDOWS)
            .ok_or_else(|| io::Error::other("Windows did not return its protected system path"))?;
        let mut system = vec![windows];
        for id in [&shell::PROGRAM_FILES, &shell::PROGRAM_FILES_X86] {
            if let Some(base) = shell::known_folder(id) {
                system.extend(
                    [
                        "Common Files",
                        "WindowsApps",
                        "ModifiableWindowsApps",
                        "Windows Defender",
                    ]
                    .map(|name| base.join(name)),
                );
            }
        }
        if let Some(local) = shell::known_folder(&shell::LOCAL_DATA) {
            system.extend(["Packages", "Microsoft", "Temp"].map(|name| local.join(name)));
        }
        if let Some(roaming) = shell::known_folder(&shell::ROAMING_DATA) {
            system.push(roaming.join("Microsoft"));
        }
        if let Some(data) = shell::known_folder(&shell::PROGRAM_DATA) {
            system.push(data.join("Microsoft"));
            system.push(data.join("Package Cache"));
        }
        let data_roots: Vec<_> = DATA_ROOTS
            .iter()
            .filter_map(|id| shell::known_folder(id))
            .collect();
        let roots: Vec<_> = INSTALL_ROOTS
            .iter()
            .filter_map(|id| shell::known_folder(id))
            .chain(data_roots.iter().cloned())
            .map(|path| path_key(&path))
            .collect();
        let aliases = app_names(app);
        let mut other_apps = Vec::new();
        let mut shared_names = false;
        for other in classic_apps()? {
            if !require_uninstalled && other.id == app.id {
                continue;
            }
            if let Some(location) = other
                .installation_hint()
                .filter(|path| is_local_path(path) && path.components().count() > 2)
            {
                let location = path_key(location);
                if !roots.contains(&location) {
                    other_apps.push(location);
                }
            }
            if app_names(&other).iter().any(|other_name| {
                aliases
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(other_name))
            }) {
                shared_names = true;
                for base in INSTALL_ROOTS
                    .iter()
                    .filter_map(|id| shell::known_folder(id))
                    .chain(data_roots.iter().cloned())
                {
                    for name in &aliases {
                        other_apps.push(path_key(&base.join(name)));
                        if let Some(publisher) = safe_name(&app.publisher) {
                            other_apps.push(path_key(&base.join(publisher).join(name)));
                        }
                    }
                }
            }
        }
        Ok(Self {
            system: system.iter().map(|path| path_key(path)).collect(),
            roots,
            other_apps,
            profile_root: shell::known_folder(&shell::USER_PROFILES).map(|path| path_key(&path)),
            shortcut_roots: SHORTCUT_ROOTS
                .iter()
                .filter_map(|(id, _)| shell::known_folder(id))
                .map(|path| path_key(&path))
                .collect(),
            shared_names,
        })
    }

    fn allowed(&self, path: &Path) -> bool {
        on_fixed_disk(path) && path.components().count() >= 3 && self.allowed_location(path)
    }

    fn allowed_location(&self, path: &Path) -> bool {
        if let Some(Component::Normal(name)) = path.components().nth(2)
            && [
                "$Recycle.Bin",
                "System Volume Information",
                "Windows",
                "Windows.old",
                "Recovery",
                "Boot",
                "PerfLogs",
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return false;
        }
        let key = path_key(path);
        if self
            .profile_root
            .as_ref()
            .is_some_and(|profiles| under(&key, profiles))
            && !self.roots.iter().any(|root| under(&key, root))
        {
            return false;
        }
        !self
            .system
            .iter()
            .chain(&self.other_apps)
            .any(|other| overlaps(&key, other))
            && !self.roots.iter().any(|root| under(root, &key))
    }

    fn allowed_shortcut(&self, candidate: &FileCandidate) -> bool {
        let key = path_key(&candidate.path);
        let Some(target) = &candidate.shortcut_target else {
            return false;
        };
        let target = path_key(target);
        on_fixed_disk(&candidate.path)
            && !self.system.iter().any(|root| under(&target, root))
            && self
                .shortcut_roots
                .iter()
                .any(|root| key != *root && under(&key, root))
            && !self
                .other_apps
                .iter()
                .any(|root| under(&key, root) || under(&target, root))
    }
}

fn on_fixed_disk(path: &Path) -> bool {
    is_local_path(path)
        && path
            .ancestors()
            .find(|root| root.components().count() == 2)
            .is_some_and(|root| {
                // The checked DOS prefix and root form a fully qualified volume root.
                unsafe { GetDriveTypeW(wide(root).as_ptr()) == 3 }
            })
}

fn path_key(path: &Path) -> String {
    let canonical = if safe_metadata(path).is_ok() {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let spelling = canonical.to_string_lossy();
    spelling
        .strip_prefix(r"\\?\")
        .unwrap_or(&spelling)
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn under(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|relative| relative.starts_with('\\'))
}

fn overlaps(left: &str, right: &str) -> bool {
    under(left, right) || under(right, left)
}

fn safe_metadata(path: &Path) -> io::Result<fs::Metadata> {
    if !is_local_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an absolute local path",
        ));
    }
    let parts: Vec<_> = path.ancestors().filter(|path| path.has_root()).collect();
    for part in parts.into_iter().rev() {
        let metadata = fs::symlink_metadata(part)?;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "The path uses a junction, link, or other reparse point",
            ));
        }
        if part == path {
            return Ok(metadata);
        }
    }
    Err(io::Error::other("The path has no accessible local root"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileIdentity {
    volume: u32,
    high: u32,
    low: u32,
    created: [u32; 2],
}

#[repr(C)]
struct FileInformation {
    attributes: u32,
    created: [u32; 2],
    accessed: [u32; 2],
    modified: [u32; 2],
    volume: u32,
    size: [u32; 2],
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(file: Handle, info: *mut FileInformation) -> i32;
}

impl FileIdentity {
    fn read(path: &Path) -> io::Result<Self> {
        let file = open_path(path, 7)?;
        // This live handle points to the item itself, even for a reparse point.
        let mut info = std::mem::MaybeUninit::<FileInformation>::uninit();
        let info = unsafe {
            if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
                return Err(io::Error::last_os_error());
            }
            info.assume_init()
        };
        Ok(Self {
            volume: info.volume,
            high: info.index_high,
            low: info.index_low,
            created: info.created,
        })
    }
}

fn open_path(path: &Path, sharing: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0x80)
        .share_mode(sharing)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)
}

fn pin_ancestors(path: &Path) -> io::Result<Vec<File>> {
    let parts: Vec<_> = path
        .ancestors()
        .skip(1)
        .filter(|ancestor| ancestor.components().count() > 2)
        .collect();
    parts
        .into_iter()
        .rev()
        .map(|part| {
            // Denying delete-sharing prevents ancestor renames during recycling.
            let handle = open_path(part, 3)?;
            if handle.metadata()?.file_attributes() & REPARSE_POINT != 0 {
                return Err(io::Error::other(
                    "A parent folder now uses a junction or link",
                ));
            }
            Ok(handle)
        })
        .collect()
}

fn validate_tree(path: &Path) -> io::Result<()> {
    let mut directories = vec![path.to_owned()];
    while let Some(path) = directories.pop() {
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "The selected folder contains a junction, link, or reparse point",
            ));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let metadata = entry.metadata()?;
                if metadata.file_attributes() & REPARSE_POINT != 0 {
                    return Err(io::Error::other(
                        "The selected folder contains a junction, link, or reparse point",
                    ));
                }
                if metadata.is_dir() {
                    directories.push(entry.path());
                }
            }
        }
    }
    Ok(())
}

pub struct CleanupResult {
    pub removed: HashSet<String>,
    pub backups: Vec<PathBuf>,
    pub failures: Vec<(String, io::Error)>,
}

pub fn preview(app: &App) -> io::Result<Vec<PreviewItem>> {
    if !app.classic() {
        return Ok(Vec::new());
    }
    let plan = Plan::capture(app);
    let scope = Scope::for_preview(app)?;
    plan.preview_items(app, &scope)
}

pub fn recycle_selected(
    app: &App,
    candidates: Vec<Candidate>,
    owner: usize,
) -> io::Result<CleanupResult> {
    let scope = Scope::after_uninstall(app)?;
    let mut result = CleanupResult {
        removed: HashSet::new(),
        backups: Vec::new(),
        failures: Vec::new(),
    };
    for candidate in candidates {
        match registration_exists(&app.id) {
            Ok(false) => {}
            changed => {
                let error = changed.err().unwrap_or_else(|| {
                    io::Error::other("The application was registered again during cleanup")
                });
                result
                    .failures
                    .push((candidate.location().into_owned(), error));
                break;
            }
        }
        let operation = match &candidate {
            Candidate::File(candidate) => recycle_one(candidate, &scope, owner).map(|()| None),
            Candidate::Settings(settings) if !scope.shared_names && settings.matches(app) => {
                settings.remove().map(Some)
            }
            Candidate::Settings(_) => Err(io::Error::other("The registry setting is now shared")),
        };
        match operation {
            Ok(backup) => {
                result.removed.insert(candidate.location().into_owned());
                result.backups.extend(backup);
            }
            Err(error) => {
                let canceled = error.kind() == io::ErrorKind::Interrupted;
                result
                    .failures
                    .push((candidate.location().into_owned(), error));
                if canceled {
                    break;
                }
            }
        }
    }
    Ok(result)
}

fn recycle_one(candidate: &FileCandidate, scope: &Scope, owner: usize) -> io::Result<()> {
    let path = &candidate.path;
    let allowed = if candidate.kind == Kind::Shortcut {
        scope.allowed_shortcut(candidate)
    } else {
        scope.allowed(path)
    };
    if !allowed {
        return Err(io::Error::other("The location is now shared or protected"));
    }
    let _ancestors = pin_ancestors(path)?;
    safe_metadata(path)?;
    validate_tree(path)?;
    if FileIdentity::read(path)? != candidate.identity
        || (candidate.kind == Kind::Shortcut && !same_shortcut(candidate))
    {
        return Err(io::Error::other(
            "The selected item was replaced after review",
        ));
    }
    shell::recycle(path, owner)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::other(
            "Windows reports that the selected item is still present",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_roots_and_other_programs_are_excluded() {
        let scope = Scope {
            system: vec![r"z:\windows".into()],
            roots: vec![r"z:\programdata".into()],
            other_apps: vec![r"z:\programdata\example\other program".into()],
            profile_root: Some(r"z:\users".into()),
            shortcut_roots: Vec::new(),
            shared_names: false,
        };
        assert!(!scope.allowed_location(Path::new(r"Z:\Windows\System32")));
        assert!(!scope.allowed_location(Path::new(r"Z:\ProgramData")));
        assert!(!scope.allowed_location(Path::new(r"Z:\ProgramData\Example")));
        assert!(scope.allowed_location(Path::new(r"Z:\ProgramData\Example\Cache")));
        assert!(!scope.allowed_location(Path::new(r"Z:\ProgramData\Example\Other Program\cache")));
        assert!(!overlaps(r"c:\apps\foo", r"c:\apps\foobar"));
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            let path = std::env::temp_dir().join(format!(
                "windows-clean-fixture-{}-{}",
                std::process::id(),
                stamp.as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn scope(&self) -> Scope {
            Scope {
                system: vec![],
                roots: vec![path_key(&self.0)],
                other_apps: vec![],
                profile_root: None,
                shortcut_roots: vec![],
                shared_names: false,
            }
        }

        fn bluestacks_plan(&self) -> Plan {
            let base = self.0.join("BlueStacks_nxt");
            fs::create_dir_all(base.join("Engine").join("Tiramisu64")).unwrap();
            fs::create_dir(base.join("Cache")).unwrap();
            fs::write(
                base.join("Engine").join("Tiramisu64").join("Data.vhdx"),
                b"fixture",
            )
            .unwrap();
            fs::write(base.join("Cache").join("cache.bin"), b"fixture").unwrap();
            fs::write(base.join("bluestacks.conf"), b"fixture").unwrap();
            Plan {
                roots: vec![(Kind::AndroidData, base)],
                shortcuts: vec![],
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            assert!(self.0.parent() == Some(std::env::temp_dir().as_path()));
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn preview_lists_app_locations_without_modifying_files() {
        let fixture = Fixture::new();
        let plan = fixture.bluestacks_plan();
        let scope = fixture.scope();
        let app = App {
            id: Identity::Classic {
                hive: Hive::User,
                view: View::Native64,
                key: "BlueStacksPreviewFixture".to_owned(),
            },
            name: "BlueStacks Preview Fixture".to_owned(),
            version: "1.0".to_owned(),
            publisher: String::new(),
            location: Some(fixture.0.join("BlueStacks_nxt")),
            uninstaller: crate::inventory::Uninstaller::Settings,
            visible: true,
            artwork: crate::inventory::Artwork::Desktop(String::new()),
        };
        let items = plan.preview_items(&app, &scope).unwrap();
        assert_eq!(items.len(), 3);
        assert!(
            fixture
                .0
                .join("BlueStacks_nxt")
                .join("bluestacks.conf")
                .is_file()
        );
        assert!(
            fixture
                .0
                .join("BlueStacks_nxt")
                .join("Engine")
                .join("Tiramisu64")
                .join("Data.vhdx")
                .is_file()
        );
        let store_app = App {
            id: Identity::Package("Store.Fixture_1.0_x64__abc".to_owned()),
            name: "Store Fixture".to_owned(),
            version: "1.0".to_owned(),
            publisher: String::new(),
            location: None,
            uninstaller: crate::inventory::Uninstaller::Package,
            visible: true,
            artwork: crate::inventory::Artwork::Package {
                app_id: String::new(),
                files: Vec::new(),
            },
        };
        assert!(preview(&store_app).unwrap().is_empty());
    }

    #[test]
    fn blue_stacks_cache_and_android_disks_can_be_selected_independently() {
        let fixture = Fixture::new();
        let plan = fixture.bluestacks_plan();
        let candidates = plan.scan(&fixture.scope()).unwrap();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].kind, Kind::Cache);
        assert_eq!(candidates[1].kind, Kind::AndroidData);
        assert_eq!(candidates[2].kind, Kind::AppData);
        assert!(candidates[1].path.ends_with("Engine"));
    }

    #[test]
    fn refuses_a_replaced_directory_before_the_shell_call() {
        let fixture = Fixture::new();
        let plan = fixture.bluestacks_plan();
        let scope = fixture.scope();
        let mut candidates = plan.scan(&scope).unwrap();
        let mut cache = candidates.remove(0);
        let unrelated = cache.path.with_extension("replacement");
        fs::create_dir(&unrelated).unwrap();
        cache.identity = FileIdentity::read(&unrelated).unwrap();
        let error = recycle_one(&cache, &scope, 0).unwrap_err();
        assert!(
            error.to_string().contains("replaced after review"),
            "{error}"
        );
        assert!(cache.path.is_dir());
    }

    #[test]
    #[ignore = "uses the Windows Recycle Bin with an isolated temporary cache folder"]
    fn recycles_only_the_selected_fixture_folder() {
        let fixture = Fixture::new();
        let scope = fixture.scope();
        let candidates = fixture.bluestacks_plan().scan(&scope).unwrap();
        recycle_one(&candidates[0], &scope, 0).unwrap();
        assert!(!candidates[0].path.exists());
        assert!(
            candidates[1]
                .path
                .join("Tiramisu64")
                .join("Data.vhdx")
                .is_file()
        );
        assert!(candidates[2].path.is_file());
    }

    #[test]
    #[ignore = "recycles only synthetic BlueStacks instance disks and data from a temporary folder"]
    fn blue_stacks_engine_cleanup_includes_all_fixture_instances() {
        let fixture = Fixture::new();
        let scope = fixture.scope();
        let plan = fixture.bluestacks_plan();
        let profile = fixture.0.join("BlueStacks_nxt");
        let second = profile.join("Engine").join("Pie64");
        fs::create_dir(&second).unwrap();
        fs::write(second.join("Data.vhdx"), b"second instance fixture").unwrap();
        let shared = profile.join("Engine").join("UserData");
        fs::create_dir(&shared).unwrap();
        fs::write(shared.join("saved-game.db"), b"local data fixture").unwrap();
        let candidates = plan.scan(&scope).unwrap();
        let engine = candidates
            .iter()
            .find(|item| item.kind == Kind::AndroidData)
            .unwrap();
        recycle_one(engine, &scope, 0).unwrap();
        assert!(!profile.join("Engine").exists());
        assert!(profile.join("Cache").join("cache.bin").is_file());
        assert!(profile.join("bluestacks.conf").is_file());
    }
}
