use std::ffi::OsStr;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::win::registry::{Hive, Key, View};
use crate::win::{expand_environment, shell, system_directory};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Identity {
    Classic { hive: Hive, view: View, key: String },
    Package(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Uninstaller {
    Msi(String),
    Executable { file: PathBuf, arguments: String },
    Package,
    Settings,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Artwork {
    Desktop(String),
    Package { app_id: String, files: Vec<PathBuf> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct App {
    pub id: Identity,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub location: Option<PathBuf>,
    pub uninstaller: Uninstaller,
    pub visible: bool,
    pub artwork: Artwork,
}

impl App {
    pub fn classic(&self) -> bool {
        matches!(self.id, Identity::Classic { .. })
    }

    pub fn installation_hint(&self) -> Option<&Path> {
        self.location
            .as_deref()
            .or_else(|| match &self.uninstaller {
                Uninstaller::Executable { file, .. } => file.parent(),
                _ => None,
            })
    }
}

pub struct Catalog {
    pub apps: Vec<App>,
    pub classic_error: Option<io::Error>,
    pub package_error: Option<io::Error>,
}

pub fn catalog() -> Catalog {
    let classic = classic_apps();
    let packaged = package_apps();
    let (mut apps, classic_error) = match classic {
        Ok(apps) => (apps, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let package_error = match packaged {
        Ok(packages) => {
            apps.extend(packages);
            None
        }
        Err(error) => Some(error),
    };
    hide_companion_packages(&mut apps);
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    Catalog {
        apps,
        classic_error,
        package_error,
    }
}

fn normalized_dir_key(path: &Path) -> String {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_owned()
}

fn shared_install_roots() -> Vec<String> {
    let mut roots = Vec::new();
    for id in [
        &shell::WINDOWS,
        &shell::PROGRAM_FILES,
        &shell::PROGRAM_FILES_X86,
        &shell::PROGRAM_DATA,
        &shell::USER_PROFILES,
        &shell::LOCAL_DATA,
        &shell::ROAMING_DATA,
    ] {
        if let Some(folder) = shell::known_folder(id) {
            roots.push(normalized_dir_key(&folder));
        }
    }
    if let Ok(system) = system_directory() {
        roots.push(normalized_dir_key(&system));
    }
    for common in [&shell::PROGRAM_FILES, &shell::PROGRAM_FILES_X86] {
        if let Some(folder) = shell::known_folder(common) {
            roots.push(normalized_dir_key(&folder.join("Common Files")));
        }
    }
    if let Some(local) = shell::known_folder(&shell::LOCAL_DATA) {
        roots.push(normalized_dir_key(&local.join("Programs")));
    }
    roots
}

fn hide_companion_packages(apps: &mut [App]) {
    let shared = shared_install_roots();
    let classic_dirs: Vec<String> = apps
        .iter()
        .filter(|app| app.visible && app.classic())
        .filter_map(App::installation_hint)
        .filter(|path| is_local_path(path) && path.components().count() >= 3)
        .map(normalized_dir_key)
        .filter(|key| !key.is_empty() && !shared.iter().any(|root| root == key))
        .collect();
    if classic_dirs.is_empty() {
        return;
    }
    for app in apps.iter_mut().filter(|app| app.visible && !app.classic()) {
        let Some(pkg_dir) = &app.location else {
            continue;
        };
        if !is_local_path(pkg_dir) {
            continue;
        }
        let pkg_key = normalized_dir_key(pkg_dir);
        if classic_dirs.iter().any(|root| {
            pkg_key == *root
                || pkg_key
                    .strip_prefix(root.as_str())
                    .is_some_and(|rest| rest.starts_with('\\'))
        }) {
            app.visible = false;
        }
    }
}

pub fn classic_apps() -> io::Result<Vec<App>> {
    let mut apps = Vec::new();
    for (hive, view) in [
        (Hive::Machine, View::Native64),
        (Hive::Machine, View::Wow32),
        (Hive::User, View::Native64),
    ] {
        if let Some(root) = Key::open(hive, view, UNINSTALL)? {
            for key in root.children()? {
                if let Some(app) = read_classic(hive, view, key)? {
                    apps.push(app);
                }
            }
        }
    }
    Ok(apps)
}

fn read_classic(hive: Hive, view: View, key: String) -> io::Result<Option<App>> {
    let Some(entry) = Key::open(hive, view, &format!(r"{UNINSTALL}\{key}"))? else {
        return Ok(None);
    };
    let name = read_text(&entry, "DisplayName");
    let visible = !name.is_empty()
        && entry.dword("SystemComponent") != Some(1)
        && entry.string("ParentKeyName").is_none()
        && !matches!(
            read_text(&entry, "ReleaseType").to_lowercase().as_str(),
            "update" | "hotfix" | "security update" | "service pack"
        );
    let command = read_text(&entry, "UninstallString");
    let uninstaller = if entry.dword("NoRemove") == Some(1) {
        Uninstaller::Settings
    } else if entry.dword("WindowsInstaller") == Some(1) && is_product_code(&key) {
        Uninstaller::Msi(key.clone())
    } else {
        registered_command(&command).unwrap_or(Uninstaller::Settings)
    };
    let raw_location = {
        let install = read_text(&entry, "InstallLocation");
        if install.is_empty() {
            read_text(&entry, "Inno Setup: App Path")
        } else {
            install
        }
    };
    let location = expanded(&raw_location);
    let location = location.trim_matches('"').trim();
    Ok(Some(App {
        id: Identity::Classic { hive, view, key },
        name,
        version: read_text(&entry, "DisplayVersion"),
        publisher: read_text(&entry, "Publisher"),
        location: (!location.is_empty()).then(|| PathBuf::from(location)),
        uninstaller,
        visible,
        artwork: Artwork::Desktop(read_text(&entry, "DisplayIcon")),
    }))
}

fn read_text(entry: &Key, name: &str) -> String {
    entry
        .string(name)
        .map(|text| text.to_string_lossy().trim().to_owned())
        .unwrap_or_default()
}

fn expanded(value: &str) -> String {
    if !value.contains('%') {
        return value.to_owned();
    }
    expand_environment(OsStr::new(value))
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn split_executable(command: &str) -> Option<(&str, &str)> {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        let (file, args) = quoted.split_once('"')?;
        return (args.is_empty() || args.starts_with(char::is_whitespace))
            .then_some((file, args.trim_start()));
    }
    let end = command
        .as_bytes()
        .windows(4)
        .enumerate()
        .find_map(|(offset, suffix)| {
            let end = offset + 4;
            (suffix.eq_ignore_ascii_case(b".exe")
                && command
                    .get(end..)?
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace))
            .then_some(end)
        })?;
    Some((&command[..end], command[end..].trim_start()))
}

fn registered_command(command: &str) -> Option<Uninstaller> {
    let expanded = expanded(command);
    let (file, args) =
        split_executable(&expanded).or_else(|| expanded.split_once(char::is_whitespace))?;
    let file = PathBuf::from(file);
    let filename = file.file_name()?.to_str()?.to_ascii_lowercase();
    if matches!(filename.as_str(), "msiexec.exe" | "msiexec") {
        return args.split_whitespace().find_map(|part| {
            let part = part.trim_matches('"');
            let code = if part.starts_with('/') || part.starts_with('-') {
                let option = part.get(1..2)?;
                if !matches!(option.to_ascii_lowercase().as_str(), "i" | "x") {
                    return None;
                }
                part.get(2..)?
            } else {
                part
            };
            is_product_code(code).then(|| Uninstaller::Msi(code.to_owned()))
        });
    }
    if !is_local_path(&file)
        || !filename.ends_with(".exe")
        || matches!(
            filename.as_str(),
            "cmd.exe"
                | "rundll32.exe"
                | "regsvr32.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "mshta.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "explorer.exe"
                | "control.exe"
                | "reg.exe"
                | "dism.exe"
        )
    {
        return None;
    }
    Some(Uninstaller::Executable {
        file,
        arguments: args.to_owned(),
    })
}

pub(crate) fn is_product_code(value: &str) -> bool {
    value.len() == 38
        && value.bytes().enumerate().all(|(index, byte)| match index {
            0 => byte == b'{',
            37 => byte == b'}',
            9 | 14 | 19 | 24 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

pub fn is_local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| {
            matches!(part, Component::Normal(name)
            if !name.to_string_lossy().contains([':', '*', '?', '\0'])
                && !name.to_string_lossy().ends_with(['.', ' ']))
        })
}

const APPX_FILTER: &str = "Get-AppxPackage -PackageTypeFilter Main,Bundle | Where-Object { !$_.NonRemovable -and !$_.IsFramework -and !$_.IsResourcePackage }";

fn appx_command(script: &str) -> io::Result<Command> {
    let system = system_directory()?;
    let mut command = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    command
        .current_dir(&system)
        .creation_flags(0x0800_0000)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]);
    Ok(command)
}

fn package_apps() -> io::Result<Vec<App>> {
    let script = format!(
        r#"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8
        $labels=@{{}}
        if (Get-Command Get-StartApps -ErrorAction SilentlyContinue) {{
            Get-StartApps -ErrorAction SilentlyContinue | ForEach-Object {{
                $family=($_.AppID -split '!',2)[0]
                if ($family -and $_.Name -and !$labels.ContainsKey($family)) {{ $labels[$family]=$_ }}
            }}
        }}
        {APPX_FILTER} | Sort-Object IsBundle -Descending | Group-Object PackageFamilyName | ForEach-Object {{
            $pkg=$_.Group[0]
            $start=$labels[$pkg.PackageFamilyName]
            $label=$start.Name
            if (!$label) {{ $label=$pkg.Name }}
            $publisher=$pkg.Publisher -replace '^CN=([^,]+).*','$1'
            if ($publisher -match '^[0-9a-f-]{{36}}$') {{ $publisher='' }}
            $appId=$start.AppID
            $main=$_.Group | Where-Object {{ !$_.IsBundle }} | Select-Object -First 1
            if (!$main) {{ $main=$pkg }}
            $appLogo=''; $tileLogo=''; $packageLogo=''
            $external=$false; $hasVisibleApp=[bool]$start
            if ($main) {{
                $manifest=Get-AppxPackageManifest -Package $main.PackageFullName -ErrorAction SilentlyContinue
                if ($manifest) {{
                    $extNode=$manifest.SelectSingleNode('//*[local-name()="AllowExternalContent"]')
                    if ($extNode -and $extNode.InnerText -eq 'true') {{ $external=$true }}
                    $entries=$manifest.SelectNodes('/*[local-name()="Package"]/*[local-name()="Applications"]/*[local-name()="Application"]')
                    $manifestId=if ($appId -like '*!*') {{ ($appId -split '!',2)[1] }} else {{ '' }}
                    $entry=$entries | Where-Object {{ $manifestId -and $_.GetAttribute('Id') -eq $manifestId }} | Select-Object -First 1
                    if (!$entry) {{ $entry=$entries | Select-Object -First 1 }}
                    if ($entry -and !$appId) {{ $appId=$pkg.PackageFamilyName+'!'+$entry.GetAttribute('Id') }}
                    if ($entry) {{
                        $visual=$entry.SelectSingleNode('*[local-name()="VisualElements"]')
                        if ($visual) {{
                            $appLogo=$visual.GetAttribute('Square44x44Logo')
                            if (!$appLogo) {{ $appLogo=$visual.GetAttribute('SmallLogo') }}
                            $tileLogo=$visual.GetAttribute('Square150x150Logo')
                        }}
                    }}
                    if (!$hasVisibleApp -and $entries) {{
                        foreach ($e in $entries) {{
                            $v=$e.SelectSingleNode('*[local-name()="VisualElements"]')
                            if ($v -and $v.GetAttribute('AppListEntry') -ne 'none') {{
                                $hasVisibleApp=$true
                                break
                            }}
                        }}
                    }}
                    $packageLogo=$manifest.Package.Properties.Logo
                }}
            }}
            if ($external -and !$hasVisibleApp) {{ return }}
            [Console]::WriteLine(('{{0}}|{{1}}|{{2}}|{{3}}|{{4}}|{{5}}|{{6}}|{{7}}|{{8}}' -f $pkg.PackageFullName,
                ($label -replace '[\r\n|]',' '),$pkg.Version,($publisher -replace '[\r\n|]',' '),
                $appId,$main.InstallLocation,$appLogo,$tileLogo,$packageLogo))
        }}"#
    );
    let output = appx_command(&script)?.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            "Windows App Package service did not return a list",
        ));
    }
    let mut apps = Vec::new();
    let text = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let columns: Vec<_> = line.split('|').collect();
        let [
            id,
            name,
            version,
            publisher,
            app_id,
            directory,
            app_logo,
            tile_logo,
            package_logo,
        ] = columns.as_slice()
        else {
            continue;
        };
        if !valid_package_id(id)
            || apps
                .iter()
                .any(|app: &App| app.id == Identity::Package((*id).to_owned()))
        {
            continue;
        }
        let location = (!directory.is_empty())
            .then(|| PathBuf::from(directory.trim_matches('"').trim()))
            .filter(|path| is_local_path(path));
        apps.push(App {
            id: Identity::Package((*id).to_owned()),
            name: (*name).to_owned(),
            version: (*version).to_owned(),
            publisher: (*publisher).to_owned(),
            location,
            uninstaller: Uninstaller::Package,
            visible: true,
            artwork: Artwork::Package {
                app_id: (*app_id).to_owned(),
                files: [*app_logo, *tile_logo, *package_logo]
                    .into_iter()
                    .filter_map(|asset| package_asset(directory, asset))
                    .collect(),
            },
        });
    }
    Ok(apps)
}

fn package_asset(directory: &str, asset: &str) -> Option<PathBuf> {
    let root = Path::new(directory);
    let relative = Path::new(asset);
    if !is_local_path(root)
        || relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let full = root.join(relative);
    is_local_path(&full).then_some(full)
}

fn valid_package_id(id: &str) -> bool {
    id.contains('_')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn package_removal_script() -> String {
    format!(
        r"$ErrorActionPreference='Stop'
         $p={APPX_FILTER} | Where-Object PackageFullName -CEQ $env:WINDOWS_CLEAN_PACKAGE
         if (!$p) {{ exit 2 }}
         Remove-AppxPackage -Package $env:WINDOWS_CLEAN_PACKAGE -Confirm:$false
         if (Get-AppxPackage -PackageTypeFilter Main,Bundle | Where-Object PackageFullName -CEQ $env:WINDOWS_CLEAN_PACKAGE) {{ exit 3 }}"
    )
}

fn remove_package(id: &str) -> io::Result<UninstallResult> {
    if !valid_package_id(id) {
        return Ok(UninstallResult::Changed);
    }
    let output = appx_command(&package_removal_script())?
        .env("WINDOWS_CLEAN_PACKAGE", id)
        .output()?;
    Ok(match output.status.code() {
        Some(0) => UninstallResult::Removed,
        Some(2) => UninstallResult::Changed,
        Some(3) => UninstallResult::StillRegistered,
        Some(code) => UninstallResult::Exit(code as u32),
        None => UninstallResult::Exit(u32::MAX),
    })
}

#[derive(Debug, PartialEq)]
pub enum UninstallResult {
    Removed,
    RestartRequired,
    StillRegistered,
    Changed,
    Exit(u32),
}

pub fn registration_exists(id: &Identity) -> io::Result<bool> {
    let Identity::Classic { hive, view, key } = id else {
        return Ok(false);
    };
    Ok(Key::open(*hive, *view, &format!(r"{UNINSTALL}\{key}"))?.is_some())
}

pub fn uninstall(app: &App) -> io::Result<UninstallResult> {
    let (hive, view, key) = match &app.id {
        Identity::Package(id) => return remove_package(id),
        Identity::Classic { hive, view, key } => (*hive, *view, key),
    };
    if read_classic(hive, view, key.clone())?.as_ref() != Some(app) {
        return Ok(UninstallResult::Changed);
    }
    let code = match &app.uninstaller {
        Uninstaller::Msi(code) => shell::uninstall(
            &system_directory()?.join("msiexec.exe"),
            &format!("/x {code} /norestart"),
        )?,
        Uninstaller::Executable { file, arguments } => {
            if !file.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "The registered uninstaller could not be found",
                ));
            }
            shell::uninstall(file, arguments)?
        }
        _ => return Ok(UninstallResult::Changed),
    };
    match code {
        1641 | 3010 => return Ok(UninstallResult::RestartRequired),
        0 => {}
        code => return Ok(UninstallResult::Exit(code)),
    }
    for _ in 0..16 {
        if !registration_exists(&app.id)? {
            return Ok(UninstallResult::Removed);
        }
        thread::sleep(Duration::from_millis(500));
    }
    Ok(UninstallResult::StillRegistered)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMOKE_PREFIX: &str = "WindowsCleanUninstallSmoke-";
    const SMOKE_EXE: &str = "windows-clean-disposable-uninstaller.exe";

    fn fixture_reg(action: &str, key: &str, args: &[&str]) -> bool {
        Command::new(system_directory().unwrap().join("reg.exe"))
            .arg(action)
            .arg(format!(r"HKCU\{UNINSTALL}\{key}"))
            .args(args)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap()
            .status
            .success()
    }

    struct UninstallFixture {
        key: String,
        folder: PathBuf,
    }

    impl Drop for UninstallFixture {
        fn drop(&mut self) {
            fixture_reg("delete", &self.key, &["/f"]);
            let _ = std::fs::remove_file(self.folder.join(SMOKE_EXE));
            let _ = std::fs::remove_dir(&self.folder);
        }
    }

    #[test]
    fn preserves_vendor_arguments_and_resolves_msi_maintenance() {
        let code = "{12345678-abcd-1234-4321-123456789abc}";
        assert_eq!(
            registered_command(&format!("MsiExec.exe /I{code}")),
            Some(Uninstaller::Msi(code.into()))
        );
        let command = r#""C:\Program Files\Example\uninst.exe" /name="A B""#;
        assert_eq!(
            registered_command(command),
            Some(Uninstaller::Executable {
                file: PathBuf::from(r"C:\Program Files\Example\uninst.exe"),
                arguments: r#"/name="A B""#.into(),
            })
        );
        assert_eq!(
            split_executable(r"C:\Program Files\Example\uninst.exe /remove"),
            Some((r"C:\Program Files\Example\uninst.exe", "/remove"))
        );
        assert!(registered_command("C:\\Windows\\System32\\cmd.exe /c something").is_none());
        assert!(registered_command("uninstall.exe /remove").is_none());
    }

    #[test]
    fn hides_sparse_companion_packages_sharing_classic_install_folder() {
        let make_classic = |name: &str, location: &str| App {
            id: Identity::Classic {
                hive: Hive::Machine,
                view: View::Native64,
                key: name.to_owned(),
            },
            name: name.to_owned(),
            version: "1.0".to_owned(),
            publisher: String::new(),
            location: Some(PathBuf::from(location)),
            uninstaller: Uninstaller::Executable {
                file: PathBuf::from(location).join("unins000.exe"),
                arguments: String::new(),
            },
            visible: true,
            artwork: Artwork::Desktop(String::new()),
        };
        let make_package = |id: &str, location: &str| App {
            id: Identity::Package(id.to_owned()),
            name: id.to_owned(),
            version: "1.0".to_owned(),
            publisher: String::new(),
            location: Some(PathBuf::from(location)),
            uninstaller: Uninstaller::Package,
            visible: true,
            artwork: Artwork::Package {
                app_id: String::new(),
                files: Vec::new(),
            },
        };
        let generic_root = shell::known_folder(&shell::PROGRAM_FILES)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let mut apps = vec![
            make_classic("LocalSend version 1.18.2", r"C:\Program Files\LocalSend\"),
            make_package(
                "LocalSend.App_1.18.2.0_x64__jmy6vbphemg6y",
                r"C:\Program Files\LocalSend",
            ),
            make_classic(
                "Kaspersky",
                r"C:\Program Files (x86)\Kaspersky Lab\Kaspersky 21.27\",
            ),
            make_package(
                "Kaspersky.ShellEx27_1.0.0.16_neutral__78azx59njhjpr",
                r"C:\Program Files (x86)\Kaspersky Lab\Kaspersky 21.27\x64",
            ),
            make_package(
                "LocalSend.Store_1.18.2.0_x64__abc",
                r"C:\Program Files\WindowsApps\LocalSend.App_1.18.2_x64__abc",
            ),
            make_classic("GenericApp", &generic_root.to_string_lossy()),
            make_package(
                "OtherApp_1.0.0.0_x64__xyz",
                &generic_root.join("OtherApp").to_string_lossy(),
            ),
        ];
        hide_companion_packages(&mut apps);
        assert!(!apps[1].visible);
        assert!(!apps[3].visible);
        assert!(apps[4].visible);
        assert!(apps[6].visible);
    }

    #[test]
    fn rejects_paths_that_escape_local_dos_namespace() {
        for path in [
            r"C:relative",
            r"\current-drive",
            r"\\server\share\a",
            r"\\?\C:\app",
            r"C:\x\..\y",
            r"C:\x:stream",
            r"C:\x.\y",
        ] {
            assert!(!is_local_path(Path::new(path)), "{path}");
        }
        assert!(is_local_path(Path::new(r"D:\Apps\Example")));
    }

    #[test]
    fn package_removal_script_checks_current_user_fixture_registration() {
        let fixture = r"
            $script:packages = @(
                [PSCustomObject]@{PackageFullName='Fixture.App_1.0.0.0_x64__test';NonRemovable=$false},
                [PSCustomObject]@{PackageFullName='Fixture.Other_1.0.0.0_x64__test';NonRemovable=$false},
                [PSCustomObject]@{PackageFullName='Fixture.Protected_1.0.0.0_x64__test';NonRemovable=$true}
            )
            function Get-AppxPackage { param($PackageTypeFilter) $script:packages }
            function Remove-AppxPackage {
                param($Package,[switch]$Confirm)
                if ($Package -cne 'Fixture.App_1.0.0.0_x64__test' -or $Confirm) { exit 11 }
                if (!$env:WINDOWS_CLEAN_FIXTURE_KEEP) {
                    $script:packages = @($script:packages | Where-Object PackageFullName -CNE $Package)
                }
            }";
        let script = format!(
            "{fixture}\n{}\nif ($script:packages.Count -ne 2) {{ exit 12 }}",
            package_removal_script()
        );
        for (id, no_op, exit) in [
            ("Fixture.App_1.0.0.0_x64__test", "", 0),
            ("Fixture.App_1.0.0.0_x64__test", "1", 3),
            ("Fixture.Protected_1.0.0.0_x64__test", "", 2),
            ("Fixture.Absent_1.0.0.0_x64__test", "", 2),
        ] {
            let output = appx_command(&script)
                .unwrap()
                .env("WINDOWS_CLEAN_PACKAGE", id)
                .env("WINDOWS_CLEAN_FIXTURE_KEEP", no_op)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(exit),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    #[ignore = "reads the current Windows desktop and packaged app inventory"]
    fn reads_live_inventory() {
        let catalog = catalog();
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
        assert!(catalog.apps.iter().any(|app| app.visible && app.classic()));
    }

    #[test]
    #[ignore = "starts and waits for the Windows where.exe utility without modifying installed apps"]
    fn waits_for_a_real_child_exit_code() {
        let executable = system_directory().unwrap().join("where.exe");
        let code = shell::uninstall(
            &executable,
            "windows-clean-deliberately-missing-test-file-84d25b.exe",
        )
        .unwrap();
        assert_eq!(code, 1);
    }

    #[test]
    #[ignore = "registers and uninstalls only a disposable test application"]
    fn uninstalls_a_disposable_desktop_registration() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let key = format!("{SMOKE_PREFIX}{}-{nonce}", std::process::id());
        let folder = std::env::temp_dir().join(&key);
        std::fs::create_dir(&folder).unwrap();
        let fixture = UninstallFixture { key, folder };
        let executable = fixture.folder.join(SMOKE_EXE);
        std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
        let command = format!(
            r#""{}" --ignored --exact inventory::tests::disposable_uninstaller_child"#,
            executable.display()
        );
        assert!(fixture_reg(
            "add",
            &fixture.key,
            &[
                "/v",
                "DisplayName",
                "/d",
                "Windows Clean Disposable Test",
                "/f"
            ]
        ));
        assert!(fixture_reg(
            "add",
            &fixture.key,
            &["/v", "UninstallString", "/d", &command, "/f"]
        ));
        let app = classic_apps()
            .unwrap()
            .into_iter()
            .find(|app| {
                matches!(
                    &app.id, Identity::Classic { hive: Hive::User, key, .. } if key == &fixture.key
                )
            })
            .unwrap();
        assert!(registration_exists(&app.id).unwrap());
        assert_eq!(uninstall(&app).unwrap(), UninstallResult::Removed);
        assert!(!registration_exists(&app.id).unwrap());
    }

    #[test]
    #[ignore = "entry point for the disposable uninstaller executable"]
    fn disposable_uninstaller_child() {
        let exe = std::env::current_exe().unwrap();
        if exe.file_name() != Some(OsStr::new(SMOKE_EXE)) {
            return;
        }
        let folder = exe.parent().unwrap();
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(
            std::fs::canonicalize(folder.parent().unwrap()).unwrap(),
            temp
        );
        let name = folder.file_name().unwrap().to_str().unwrap();
        let suffix = name.strip_prefix(SMOKE_PREFIX).unwrap();
        let (pid, nonce) = suffix.split_once('-').unwrap();
        assert!(pid.parse::<u32>().is_ok() && nonce.parse::<u128>().is_ok());
        assert!(fixture_reg("delete", name, &["/f"]));
    }
}
