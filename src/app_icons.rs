use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::inventory::{App, Artwork, Uninstaller, is_local_path, is_product_code};
use crate::win::icons::{self, Icon, Imaging};
use crate::win::registry::{Hive, Key, View};
use crate::win::{expand_environment, shell, system_directory};

type IconLocation = (PathBuf, i32);

struct IndexedShortcut {
    shortcut: shell::Shortcut,
    tokens: Vec<String>,
}

struct ShortcutIndex {
    by_key: HashMap<String, Vec<shell::Shortcut>>,
    entries: Vec<IndexedShortcut>,
}

struct IconLoader {
    size: u16,
    imaging: Option<Imaging>,
}

pub struct Resolver {
    loader: IconLoader,
    shortcuts: Option<ShortcutIndex>,
    app_paths: Option<HashMap<String, Vec<PathBuf>>>,
}

impl Resolver {
    pub fn new(size: u16) -> Self {
        Self {
            loader: IconLoader {
                size,
                imaging: Imaging::new(),
            },
            shortcuts: None,
            app_paths: None,
        }
    }

    pub fn load_published(&self, app: &App) -> Option<Icon> {
        match &app.artwork {
            Artwork::Desktop(location) => self.desktop_registered(app, location),
            Artwork::Package { app_id, files } => {
                for file in files {
                    if let Some(imaging) = &self.loader.imaging {
                        for image in asset_variants(file, self.loader.size) {
                            if let Some(icon) = imaging.load_icon(&image) {
                                return Some(icon);
                            }
                        }
                    }
                }
                valid_app_id(app_id)
                    .then(|| Icon::from_app_id(app_id, self.loader.size))
                    .flatten()
            }
        }
    }

    fn desktop_registered(&self, app: &App, registered: &str) -> Option<Icon> {
        if let Some(location) = parse_registered_location(app, registered)
            && let Some(icon) = self.loader.load_location(&location)
        {
            return Some(icon);
        }
        let product = match (&app.uninstaller, &app.id) {
            (Uninstaller::Msi(product), _) => Some(product.as_str()),
            (_, crate::inventory::Identity::Classic { key, .. }) if is_product_code(key) => {
                Some(key.as_str())
            }
            _ => None,
        };
        if let Some(product) = product
            && let Some(location) =
                icons::installer_icon(product).and_then(|value| parse_location(&value))
            && let Some(icon) = self.loader.load_location(&location)
        {
            return Some(icon);
        }
        None
    }

    pub fn load_local_match(&mut self, app: &App) -> Option<Icon> {
        if !app.classic() {
            return None;
        }
        let keys = app_names(app);
        let shortcuts = self.shortcuts.get_or_insert_with(start_menu_index);
        for key in &keys {
            if let Some(links) = shortcuts.by_key.get(key) {
                for shortcut in ordered_shortcuts(app, links) {
                    if let Some(icon) = self.loader.load_shortcut(shortcut) {
                        return Some(icon);
                    }
                }
            }
        }
        if let Some(root) = app
            .installation_hint()
            .filter(|path| is_dedicated_app_folder(path))
        {
            let root_prefix = normalized_folder_prefix(root);
            let tokens = app_tokens(&app.name);
            let mut folder_links: Vec<_> = shortcuts
                .entries
                .iter()
                .filter(|entry| shortcut_matches_folder(&entry.shortcut, &root_prefix))
                .collect();
            folder_links.sort_by_key(|entry| {
                let overlap = token_overlap(&tokens, &entry.tokens);
                (usize::MAX - overlap, entry.tokens.len())
            });
            for entry in folder_links {
                if let Some(icon) = self.loader.load_shortcut(&entry.shortcut) {
                    return Some(icon);
                }
            }
        }
        let app_paths = self.app_paths.get_or_insert_with(app_paths_index);
        for key in &keys {
            if let Some(paths) = app_paths.get(key) {
                for path in paths {
                    if let Some(icon) = self.loader.load_file(path, 0) {
                        return Some(icon);
                    }
                }
            }
        }
        if let Some(location) = app
            .installation_hint()
            .filter(|path| is_dedicated_app_folder(path))
        {
            for file in find_executables(app, location, &keys) {
                if let Some(icon) = self.loader.load_file(&file, 0) {
                    return Some(icon);
                }
            }
        }
        if let Uninstaller::Executable { file, .. } = &app.uninstaller
            && is_application_target(file)
            && file.is_file()
            && let Some(icon) = self.loader.load_file(file, 0)
        {
            return Some(icon);
        }
        None
    }
}

impl IconLoader {
    fn load_shortcut(&self, shortcut: &shell::Shortcut) -> Option<Icon> {
        if let Some(icon) = shortcut
            .icon
            .as_ref()
            .and_then(|location| self.load_location(location))
        {
            return Some(icon);
        }
        if let Some(target) = &shortcut.target
            && is_application_target(target)
        {
            return self.load_file(target, 0);
        }
        None
    }

    fn load_location(&self, (file, index): &IconLocation) -> Option<Icon> {
        self.load_file(file, *index)
    }

    fn load_file(&self, file: &Path, index: i32) -> Option<Icon> {
        if !is_local_path(file) || !file.is_file() {
            return None;
        }
        let magic = read_magic(file);
        let extension = file
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        if matches!(magic, Some([0x00, 0x00, 0x01, 0x00])) {
            return Icon::from_ico_file(file, self.size)
                .or_else(|| Icon::from_resource(file, index, self.size))
                .or_else(|| {
                    (index == 0)
                        .then(|| self.imaging.as_ref().and_then(|im| im.load_icon(file)))
                        .flatten()
                });
        }
        if matches!(magic, Some([b'M', b'Z', ..]))
            && extension.as_deref().is_none_or(|ext| {
                matches!(
                    ext,
                    "exe" | "dll" | "icl" | "cpl" | "mun" | "ocx" | "scr" | "ico"
                )
            })
        {
            return Icon::from_resource(file, index, self.size).or_else(|| {
                (index != 0)
                    .then(|| Icon::from_resource(file, 0, self.size))
                    .flatten()
            });
        }
        if index == 0 && is_raster_magic(magic) {
            return self.imaging.as_ref().and_then(|im| im.load_icon(file));
        }
        let ext = extension.as_deref()?;
        if !matches!(
            ext,
            "exe" | "ico" | "dll" | "icl" | "cpl" | "mun" | "ocx" | "scr"
        ) {
            return None;
        }
        if ext == "ico"
            && let Some(icon) = Icon::from_ico_file(file, self.size)
        {
            return Some(icon);
        }
        Icon::from_resource(file, index, self.size).or_else(|| {
            (index != 0)
                .then(|| Icon::from_resource(file, 0, self.size))
                .flatten()
        })
    }
}

fn read_magic(file: &Path) -> Option<[u8; 4]> {
    // Reading only the 4-byte header identifies extensionless MSI icons without loading large files.
    let mut header = [0_u8; 4];
    let mut handle = fs::File::open(file).ok()?;
    let read = handle.read(&mut header).ok()?;
    (read == 4).then_some(header)
}

fn is_raster_magic(magic: Option<[u8; 4]>) -> bool {
    matches!(
        magic,
        Some([0x89, b'P', b'N', b'G'])
            | Some([b'B', b'M', ..])
            | Some([0xff, 0xd8, 0xff, ..])
            | Some([b'G', b'I', b'F', b'8'])
    )
}

fn split_location_parts(value: &str) -> Option<(PathBuf, i32)> {
    let value = value.trim().trim_start_matches('@').trim();
    let (file, index) = if let Some(quoted) = value.strip_prefix('"') {
        let (file, suffix) = quoted.split_once('"')?;
        let suffix = suffix.trim();
        if suffix.is_empty() {
            split_index(file)
        } else {
            let rest = suffix.strip_prefix(',')?.trim();
            if rest.is_empty() {
                (file, 0)
            } else {
                (file, rest.parse().ok()?)
            }
        }
    } else {
        split_index(value)
    };
    let file = file.trim().replace('/', "\\");
    let path = PathBuf::from(expand_environment(OsStr::new(&file)).ok()?);
    Some((path, index))
}

fn parse_location(value: &str) -> Option<IconLocation> {
    let (path, index) = split_location_parts(value)?;
    is_local_path(&path).then_some((path, index))
}

fn parse_registered_location(app: &App, value: &str) -> Option<IconLocation> {
    if let Some(location) = parse_location(value) {
        return Some(location);
    }
    let (relative, index) = split_location_parts(value)?;
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    if let Some(root) = app.installation_hint() {
        let candidate = root.join(&relative);
        if is_local_path(&candidate) && candidate.is_file() {
            return Some((candidate, index));
        }
    }
    if let Ok(system) = system_directory() {
        let candidate = system.join(&relative);
        if is_local_path(&candidate) && candidate.is_file() && is_application_target(&candidate) {
            return Some((candidate, index));
        }
    }
    None
}

fn split_index(value: &str) -> (&str, i32) {
    if let Some((file, index)) = value.rsplit_once(',') {
        let trimmed = index.trim();
        if trimmed.is_empty() {
            return (file, 0);
        }
        if let Ok(parsed) = trimmed.parse() {
            return (file, parsed);
        }
    }
    (value, 0)
}

fn is_application_target(file: &Path) -> bool {
    file.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "cmd.exe"
                    | "powershell.exe"
                    | "pwsh.exe"
                    | "msiexec.exe"
                    | "wscript.exe"
                    | "cscript.exe"
                    | "rundll32.exe"
                    | "explorer.exe"
            )
        })
}

fn valid_app_id(value: &str) -> bool {
    value.split_once('!').is_some_and(|(family, app)| {
        !family.is_empty()
            && !app.is_empty()
            && !app.contains('!')
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".!_-".contains(&byte))
    })
}

fn asset_variants(file: &Path, size: u16) -> Vec<PathBuf> {
    let Some(stem) = file
        .file_stem()
        .and_then(OsStr::to_str)
        .map(str::to_lowercase)
    else {
        return Vec::new();
    };
    let Some(parent) = file.parent() else {
        return Vec::new();
    };
    let mut candidates = vec![((3, 0), file.to_path_buf())];
    for entry in fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
    {
        let variant = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let folder_qualifiers = variant
                .file_name()
                .and_then(OsStr::to_str)
                .map(str::to_lowercase);
            for sub in fs::read_dir(&variant)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
            {
                let sub_path = sub.path();
                if sub.file_type().is_ok_and(|t| t.is_file())
                    && let Some((rating, path)) = rate_asset_variant(
                        file,
                        &stem,
                        &sub_path,
                        folder_qualifiers.as_deref(),
                        size,
                    )
                {
                    candidates.push((rating, path));
                }
            }
            continue;
        }
        if kind.is_file()
            && let Some((rating, path)) = rate_asset_variant(file, &stem, &variant, None, size)
        {
            candidates.push((rating, path));
        }
    }
    candidates.sort_unstable();
    candidates.into_iter().map(|(_, path)| path).collect()
}

fn rate_asset_variant(
    base_file: &Path,
    stem: &str,
    variant: &Path,
    folder_qualifiers: Option<&str>,
    size: u16,
) -> Option<((u16, u16), PathBuf)> {
    if !variant
        .extension()
        .zip(base_file.extension())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return None;
    }
    let name = variant
        .file_stem()
        .and_then(OsStr::to_str)
        .map(str::to_lowercase)?;
    let qualifiers = name
        .strip_prefix(stem)
        .and_then(|value| value.strip_prefix('.'))
        .or_else(|| (name == stem).then_some(folder_qualifiers).flatten())?;
    let number = |factors: &str| factors.split('_').next()?.parse::<u16>().ok();
    let rating = if let Some(pixels) = qualifiers.strip_prefix("targetsize-").and_then(number) {
        let rank = if qualifiers.ends_with("_altform-unplated") {
            0
        } else if qualifiers.contains("lightunplated") {
            2
        } else {
            1
        };
        (rank, pixels.abs_diff(size) + u16::from(pixels < size) * 8)
    } else {
        let scale = qualifiers.strip_prefix("scale-").and_then(number)?;
        let pixels = (u32::from(scale) * 44 / 100).min(512) as u16;
        (4, pixels.abs_diff(size))
    };
    Some((rating, variant.to_path_buf()))
}

fn name_key(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn app_tokens(name: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            if current.len() >= 2 && seen.insert(current.clone()) {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 && seen.insert(current.clone()) {
        tokens.push(current);
    }
    tokens
}

fn token_overlap(app_tokens: &[String], candidate_tokens: &[String]) -> usize {
    if app_tokens.is_empty() || candidate_tokens.is_empty() {
        return 0;
    }
    app_tokens
        .iter()
        .filter(|token| {
            candidate_tokens.iter().any(|cand| {
                cand == *token
                    || (token.len() >= 3 && cand.contains(token.as_str()))
                    || (cand.len() >= 3 && token.contains(cand.as_str()))
            })
        })
        .count()
}

fn app_names(app: &App) -> Vec<String> {
    let mut names = Vec::new();
    let mut push_unique = |candidate: String| {
        if !candidate.is_empty() && !names.contains(&candidate) {
            names.push(candidate);
        }
    };
    push_unique(name_key(&app.name));
    push_unique(short_name_key(&app.name, &app.version));
    if !app.publisher.is_empty() {
        let mut prefixes = vec![app.publisher.as_str()];
        if let Some(first) = app.publisher.split_whitespace().next()
            && first.len() >= 3
        {
            prefixes.push(first);
        }
        for prefix in prefixes {
            let trimmed = app.name.trim_start();
            if trimmed.len() > prefix.len()
                && trimmed
                    .get(..prefix.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                && trimmed
                    .get(prefix.len()..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            {
                let rest = trimmed[prefix.len()..].trim_start();
                push_unique(name_key(rest));
                push_unique(short_name_key(rest, &app.version));
            }
        }
    }
    names
}

fn short_name_key(name: &str, version: &str) -> String {
    let mut units: Vec<_> = name.split_whitespace().collect();
    while let Some(tail) = units.last() {
        let lowered = tail.trim_matches(['(', ')', ',']).to_ascii_lowercase();
        let arch = matches!(
            lowered.as_str(),
            "x64" | "x86" | "arm64" | "64-bit" | "32-bit" | "64bit" | "32bit"
        );
        let number = lowered.trim_start_matches('v');
        let semver = number.contains('.')
            && number.bytes().any(|byte| byte.is_ascii_digit())
            && number
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.');
        if !arch
            && !semver
            && lowered != "version"
            && (version.is_empty() || !lowered.eq_ignore_ascii_case(version))
        {
            break;
        }
        units.pop();
    }
    name_key(&units.join(" "))
}

fn is_utility_shortcut(stem: &str) -> bool {
    let key = name_key(stem);
    [
        "uninstall",
        "remove",
        "readme",
        "help",
        "manual",
        "website",
        "license",
        "changelog",
    ]
    .iter()
    .any(|word| key.contains(word))
}

fn start_menu_index() -> ShortcutIndex {
    let folders = [
        (&shell::START_MENU_APPS, 4_u8),
        (&shell::COMMON_START_MENU_APPS, 4),
        (&shell::DESKTOP, 0),
        (&shell::PUBLIC_DESKTOP, 0),
    ];
    let mut pending: Vec<_> = folders
        .iter()
        .filter_map(|(id, depth)| shell::known_folder(id).map(|folder| (folder, *depth)))
        .collect();
    let mut by_key = HashMap::<String, Vec<shell::Shortcut>>::new();
    let mut entries = Vec::new();
    while let Some((folder, depth)) = pending.pop() {
        if !is_local_path(&folder) {
            continue;
        }
        for entry in fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth > 0 {
                pending.push((path, depth - 1));
            } else if kind.is_file()
                && let Some(name) = path.file_stem().and_then(OsStr::to_str)
                && !is_utility_shortcut(name)
                && let Some(link) = read_start_menu_entry(&path)
                && (link.icon.is_some() || link.target.is_some())
            {
                let full_key = name_key(name);
                let short_key = short_name_key(name, "");
                by_key
                    .entry(full_key.clone())
                    .or_default()
                    .push(link.clone());
                if !short_key.is_empty() && short_key != full_key {
                    by_key.entry(short_key).or_default().push(link.clone());
                }
                entries.push(IndexedShortcut {
                    shortcut: link,
                    tokens: app_tokens(name),
                });
            }
        }
    }
    ShortcutIndex { by_key, entries }
}

fn read_start_menu_entry(path: &Path) -> Option<shell::Shortcut> {
    let extension = path.extension()?;
    if extension.eq_ignore_ascii_case("lnk") {
        return shell::read_shortcut(path, true).ok();
    }
    if !extension.eq_ignore_ascii_case("url") {
        return None;
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(16 * 1024)
        .read_to_end(&mut data)
        .ok()?;
    let contents = if let Some(bytes) = data.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        String::from_utf8(data).ok()?
    };
    let mut icon = None;
    let mut index = 0;
    for (key, value) in contents.lines().filter_map(|line| line.split_once('=')) {
        if key
            .trim()
            .trim_start_matches('\u{feff}')
            .eq_ignore_ascii_case("IconFile")
        {
            icon = parse_location(value);
        } else if key.trim().eq_ignore_ascii_case("IconIndex") {
            index = value.trim().parse().ok()?;
        }
    }
    let (file, _) = icon?;
    Some(shell::Shortcut {
        target: None,
        icon: Some((file, index)),
    })
}

fn normalized_folder_prefix(root: &Path) -> String {
    let normalized = root
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    format!("{}\\", normalized.trim_end_matches('\\'))
}

fn shortcut_matches_folder(shortcut: &shell::Shortcut, root_prefix: &str) -> bool {
    let matches_path = |path: &Path| {
        path.to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', "\\")
            .starts_with(root_prefix)
    };
    shortcut.target.as_deref().is_some_and(matches_path)
        || shortcut
            .icon
            .as_ref()
            .is_some_and(|(path, _)| matches_path(path))
}

fn ordered_shortcuts<'a>(app: &App, links: &'a [shell::Shortcut]) -> Vec<&'a shell::Shortcut> {
    let mut ordered: Vec<_> = links.iter().collect();
    if let Some(root) = app.installation_hint() {
        let prefix = normalized_folder_prefix(root);
        ordered.sort_by_key(|link| usize::from(!shortcut_matches_folder(link, &prefix)));
    }
    ordered
}

fn app_paths_index() -> HashMap<String, Vec<PathBuf>> {
    const APP_PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";
    let mut index = HashMap::<String, Vec<PathBuf>>::new();
    for (hive, view) in [
        (Hive::Machine, View::Native64),
        (Hive::Machine, View::Wow32),
        (Hive::User, View::Native64),
    ] {
        let Ok(Some(root)) = Key::open(hive, view, APP_PATHS) else {
            continue;
        };
        let Ok(children) = root.children() else {
            continue;
        };
        for child in children {
            let Ok(Some(entry)) = Key::open(hive, view, &format!(r"{APP_PATHS}\{child}")) else {
                continue;
            };
            let Some(raw) = entry.string("") else {
                continue;
            };
            let text = raw.to_string_lossy();
            let text = text.trim().trim_matches('"');
            if text.is_empty() {
                continue;
            }
            let Ok(expanded) = expand_environment(OsStr::new(text)) else {
                continue;
            };
            let candidate = PathBuf::from(expanded);
            if !is_local_path(&candidate) || !is_application_target(&candidate) {
                continue;
            }
            let subkey_stem = Path::new(&child)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or(&child);
            for key in [
                name_key(subkey_stem),
                short_name_key(subkey_stem, ""),
                candidate
                    .file_stem()
                    .and_then(OsStr::to_str)
                    .map(name_key)
                    .unwrap_or_default(),
            ] {
                if !key.is_empty() {
                    let list = index.entry(key).or_default();
                    if !list.contains(&candidate) {
                        list.push(candidate.clone());
                    }
                }
            }
        }
    }
    index
}

fn is_dedicated_app_folder(root: &Path) -> bool {
    if !is_local_path(root) || root.components().count() < 3 {
        return false;
    }
    let normalized = normalized_folder_prefix(root);
    let mut shared = Vec::new();
    for id in [
        &shell::WINDOWS,
        &shell::PROGRAM_FILES,
        &shell::PROGRAM_FILES_X86,
        &shell::PROGRAM_DATA,
        &shell::USER_PROFILES,
        &shell::LOCAL_DATA,
        &shell::ROAMING_DATA,
        &shell::LOW_DATA,
        &shell::PROGRAMS_USER,
        &shell::DESKTOP,
        &shell::PUBLIC_DESKTOP,
        &shell::START_MENU_APPS,
        &shell::COMMON_START_MENU_APPS,
    ] {
        if let Some(folder) = shell::known_folder(id) {
            shared.push(normalized_folder_prefix(&folder));
        }
    }
    if let Ok(system) = system_directory() {
        shared.push(normalized_folder_prefix(&system));
    }
    for common in [&shell::PROGRAM_FILES, &shell::PROGRAM_FILES_X86] {
        if let Some(folder) = shell::known_folder(common) {
            shared.push(normalized_folder_prefix(&folder.join("Common Files")));
        }
    }
    if let Some(local) = shell::known_folder(&shell::LOCAL_DATA) {
        shared.push(normalized_folder_prefix(&local.join("Programs")));
    }
    !shared.iter().any(|entry| entry == &normalized)
}

fn is_helper_stem(key: &str) -> bool {
    [
        "uninst",
        "setup",
        "update",
        "helper",
        "crash",
        "report",
        "remove",
        "service",
        "repair",
        "bootstrap",
        "maintenancetool",
        "vcredist",
        "dxsetup",
        "redist",
        "settings",
        "config",
        "diag",
    ]
    .iter()
    .any(|word| key.contains(word))
}

fn label_matches_app(names: &[String], label: &str) -> bool {
    for candidate in [name_key(label), short_name_key(label, "")] {
        if candidate.is_empty() {
            continue;
        }
        if names.iter().any(|name| {
            *name == candidate
                || (name.len().min(candidate.len()) >= 5
                    && (name.contains(&candidate) || candidate.contains(name)))
        }) {
            return true;
        }
    }
    false
}

fn find_executables(app: &App, root: &Path, names: &[String]) -> Vec<PathBuf> {
    if !is_dedicated_app_folder(root) {
        return Vec::new();
    }
    let query_tokens = app_tokens(&app.name);
    let mut ranked = Vec::new();
    let mut depth0_exes = Vec::new();
    let mut bin_exes = Vec::new();
    let mut depth0_icos = Vec::new();
    let mut folders = vec![(root.to_path_buf(), 0_usize)];
    let mut scanned = 0_usize;
    'folders: while let Some((folder, depth)) = folders.pop() {
        for entry in fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            scanned += 1;
            if scanned > 4096 {
                break 'folders;
            }
            let file = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < 2 {
                folders.push((file, depth + 1));
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Some(stem) = file.file_stem().and_then(OsStr::to_str) else {
                continue;
            };
            let is_exe = file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            let is_ico = !is_exe
                && file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ico"));
            if (!is_exe && !is_ico)
                || matches!(&app.uninstaller, Uninstaller::Executable { file: uninstaller, .. } if file == *uninstaller)
                || (is_exe && !is_application_target(&file))
            {
                continue;
            }
            let key = name_key(stem);
            if names.contains(&key) {
                ranked.push((0_u8, 0_usize, depth, u8::from(is_ico), file));
                continue;
            }
            if is_helper_stem(&key) {
                continue;
            }
            if is_exe
                && icons::executable_labels(&file)
                    .iter()
                    .any(|label| label_matches_app(names, label))
            {
                ranked.push((1, 0, depth, 0, file));
                continue;
            }
            let overlap = token_overlap(&query_tokens, &app_tokens(stem));
            if overlap > 0 {
                ranked.push((2, usize::MAX - overlap, depth, u8::from(is_ico), file));
                continue;
            }
            if depth == 0 {
                if is_exe {
                    depth0_exes.push(file);
                } else {
                    depth0_icos.push(file);
                }
            } else if depth == 1
                && is_exe
                && file
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(OsStr::to_str)
                    .is_some_and(|dir| {
                        matches!(dir.to_ascii_lowercase().as_str(), "bin" | "app" | "game")
                    })
            {
                bin_exes.push(file);
            }
        }
    }
    ranked.sort();
    let mut results: Vec<_> = ranked.into_iter().map(|(_, _, _, _, path)| path).collect();
    if depth0_exes.len() == 1 {
        results.extend(depth0_exes);
    }
    if bin_exes.len() == 1 {
        results.extend(bin_exes);
    }
    if depth0_icos.len() == 1 {
        results.extend(depth0_icos);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Identity;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "windows-clean-icons-{label}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn minimal_ico_bytes() -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1150);
        // ICONDIR: reserved=0, type=1 (icon), count=1
        bytes.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        // ICONDIRENTRY: 16x16, 0 colors, reserved=0, planes=1, bpp=32, bytes_in_res=1128, offset=22
        bytes.extend_from_slice(&[16, 16, 0, 0]);
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&32_u16.to_le_bytes());
        bytes.extend_from_slice(&1128_u32.to_le_bytes());
        bytes.extend_from_slice(&22_u32.to_le_bytes());
        // BITMAPINFOHEADER (40 bytes): width=16, height=32 (XOR+AND), planes=1, bpp=32, image_size=1088
        bytes.extend_from_slice(&40_u32.to_le_bytes());
        bytes.extend_from_slice(&16_i32.to_le_bytes());
        bytes.extend_from_slice(&32_i32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&32_u16.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&1088_u32.to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        // 16x16 BGRA pixels (solid opaque accent pixel) + 16x4 AND mask
        for _ in 0..(16 * 16) {
            bytes.extend_from_slice(&[0xf2, 0xe7, 0x88, 0xff]);
        }
        bytes.extend_from_slice(&[0; 16 * 4]);
        bytes
    }

    fn dummy_app(name: &str, publisher: &str, location: PathBuf) -> App {
        let uninstaller = location.join("unins000.exe");
        App {
            id: Identity::Classic {
                hive: Hive::User,
                view: View::Native64,
                key: name.to_owned(),
            },
            name: name.to_owned(),
            version: String::new(),
            publisher: publisher.to_owned(),
            location: Some(location),
            uninstaller: Uninstaller::Executable {
                file: uninstaller,
                arguments: String::new(),
            },
            visible: true,
            artwork: Artwork::Desktop(String::new()),
        }
    }

    #[test]
    fn parses_exact_resource_and_keeps_commas_in_paths() {
        let (path, index) = parse_location(r#"@"C:\Demo, LLC\demo.exe", -17"#).unwrap();
        assert_eq!(path, Path::new(r"C:\Demo, LLC\demo.exe"));
        assert_eq!(index, -17);
        assert_eq!(parse_location(r"C:\Demo, LLC\demo.exe").unwrap().1, 0);
        assert_eq!(parse_location(r#""C:\Demo\demo.exe,2""#).unwrap().1, 2);
        assert_eq!(
            parse_location(r#""C:\Demo\demo.exe","#).unwrap(),
            (PathBuf::from(r"C:\Demo\demo.exe"), 0)
        );
        assert_eq!(
            parse_location(r"C:\Demo\demo.exe,").unwrap(),
            (PathBuf::from(r"C:\Demo\demo.exe"), 0)
        );
        assert!(parse_location(r"\\server\share\demo.exe,0").is_none());
    }

    #[test]
    fn loads_ico_bytes_from_extensionless_and_misnamed_files() {
        let dir = TempDir::new("ico-formats");
        let bytes = minimal_ico_bytes();
        let resolver = Resolver::new(32);
        for name in ["ARPIco", "ARPPRODUCTICON.exe", "product.ico"] {
            let file = dir.0.join(name);
            fs::write(&file, &bytes).unwrap();
            assert!(resolver.loader.load_file(&file, 0).is_some(), "{name}");
        }
    }

    #[test]
    fn ranks_executables_in_dedicated_folders_and_skips_shared_roots() {
        let dir = TempDir::new("ranking");

        let stronghold_dir = dir.0.join("Stronghold Crusader - Definitive Edition");
        fs::create_dir(&stronghold_dir).unwrap();
        fs::write(stronghold_dir.join("unins000.exe"), b"").unwrap();
        fs::write(stronghold_dir.join("UnityCrashHandler64.exe"), b"").unwrap();
        let stronghold_exe = stronghold_dir.join("Stronghold Crusader Definitive Edition.exe");
        fs::write(&stronghold_exe, b"").unwrap();
        let stronghold = dummy_app("Stronghold Crusader: D.E.", "", stronghold_dir.clone());
        let found = find_executables(&stronghold, &stronghold_dir, &app_names(&stronghold));
        assert_eq!(found.first(), Some(&stronghold_exe));

        let pes_dir = dir.0.join("eFootball PES 2021");
        fs::create_dir(&pes_dir).unwrap();
        fs::write(pes_dir.join("Settings.exe"), b"").unwrap();
        let pes_exe = pes_dir.join("PES2021.exe");
        fs::write(&pes_exe, b"").unwrap();
        let pes = dummy_app("eFootball PES 2021", "", pes_dir.clone());
        let found = find_executables(&pes, &pes_dir, &app_names(&pes));
        assert_eq!(found.first(), Some(&pes_exe));

        let pt_dir = dir.0.join("Cisco Packet Tracer 8.2.2");
        fs::create_dir_all(pt_dir.join("bin")).unwrap();
        let pt_exe = pt_dir.join("bin").join("PacketTracer.exe");
        fs::write(&pt_exe, b"").unwrap();
        let pt = dummy_app("Cisco Packet Tracer 8.2.2 64Bit", "Cisco", pt_dir.clone());
        assert!(app_names(&pt).contains(&"packettracer".to_owned()));
        let found = find_executables(&pt, &pt_dir, &app_names(&pt));
        assert_eq!(found.first(), Some(&pt_exe));

        if let Some(pf) = shell::known_folder(&shell::PROGRAM_FILES) {
            assert!(!is_dedicated_app_folder(&pf));
            assert!(!is_dedicated_app_folder(&pf.join("Common Files")));
            assert!(is_dedicated_app_folder(
                &pf.join("Common Files")
                    .join("Apple")
                    .join("Mobile Device Support")
            ));
        }
        if let Ok(sys) = system_directory() {
            assert!(!is_dedicated_app_folder(&sys));
        }
    }

    #[test]
    fn loads_windows_stock_fallback_icons() {
        assert!(Icon::stock(icons::StockKind::Application, 32).is_some());
        assert!(Icon::stock(icons::StockKind::Installer, 32).is_some());
    }

    #[test]
    fn reads_the_embedded_product_icon_at_small_and_large_sizes() {
        for size in [16, 32, 48, 256] {
            assert!(!crate::win::icons::brand(size).is_null());
        }
    }

    #[test]
    #[ignore = "reads real application registrations and installed artwork"]
    fn resolves_live_desktop_and_store_artwork() {
        let started = std::time::Instant::now();
        let catalog = crate::inventory::catalog();
        eprintln!("Catalog loaded in {:.2?}.", started.elapsed());
        assert!(
            catalog.classic_error.is_none(),
            "{:?}",
            catalog.classic_error
        );
        assert!(
            catalog.package_error.is_none(),
            "{:?}",
            catalog.package_error
        );
        let mut resolver = Resolver::new(32);
        let mut totals = [(0, 0); 2];
        for app in catalog.apps.into_iter().filter(|app| app.visible) {
            let group = &mut totals[usize::from(!app.classic())];
            group.0 += 1;
            let found = resolver
                .load_published(&app)
                .or_else(|| resolver.load_local_match(&app))
                .is_some();
            group.1 += usize::from(found);
        }
        eprintln!(
            "Desktop icons: {}/{}. Store icons: {}/{}.",
            totals[0].1, totals[0].0, totals[1].1, totals[1].0
        );
        assert!(totals.iter().all(|(_, found)| *found > 0));
    }
}
