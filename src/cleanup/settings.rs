use std::io;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::inventory::App;
use crate::win::registry::{delete_user_settings_leaf, user_settings_stamp};
use crate::win::{shell, system_directory};

use super::{app_names, safe_metadata, safe_name};

#[derive(Clone, Debug)]
pub struct Settings {
    vendor: String,
    app: String,
    stamp: u64,
}

impl Settings {
    pub fn display_path(&self) -> String {
        format!(r"HKCU\Software\{}\{}", self.vendor, self.app)
    }

    pub fn scan(app: &App) -> Vec<Self> {
        let Some(vendor) =
            safe_name(&app.publisher).filter(|name| registry_vendor_is_specific(name))
        else {
            return Vec::new();
        };
        app_names(app)
            .into_iter()
            .filter(|name| !name.eq_ignore_ascii_case(vendor))
            .filter_map(|app| {
                let stamp = user_settings_stamp(vendor, &app).ok().flatten()?;
                Some(Self {
                    vendor: vendor.into(),
                    app,
                    stamp,
                })
            })
            .collect()
    }

    pub fn matches(&self, app: &App) -> bool {
        app.publisher.trim().eq_ignore_ascii_case(&self.vendor)
            && app_names(app)
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&self.app))
    }

    pub fn remove(&self) -> io::Result<PathBuf> {
        if user_settings_stamp(&self.vendor, &self.app)? != Some(self.stamp) {
            return Err(io::Error::other(
                "The registry setting changed after review",
            ));
        }
        let base = shell::known_folder(&shell::LOCAL_DATA)
            .ok_or_else(|| io::Error::other("The backup folder is unavailable"))?;
        safe_metadata(&base)?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        let backup = base.join(format!(
            "Windows Clean Registry Backup {}-{}",
            timestamp.as_nanos(),
            std::process::id()
        ));
        // A new directory avoids overwriting another backup or writing through a pre-existing link.
        std::fs::create_dir(&backup)?;
        let file = backup.join("app-settings.reg");
        let system = system_directory()?;
        let status = Command::new(system.join("reg.exe"))
            .current_dir(&system)
            .creation_flags(0x0800_0000)
            .args(["export", &self.display_path()])
            .arg(&file)
            .output()?
            .status;
        if !status.success() || !std::fs::metadata(&file).is_ok_and(|metadata| metadata.len() > 0) {
            return Err(io::Error::other(
                "Windows could not back up the registry setting",
            ));
        }
        delete_user_settings_leaf(&self.vendor, &self.app, self.stamp)
            .map_err(|error| io::Error::other(format!("{error}\nBackup: {}", file.display())))?;
        Ok(file)
    }
}

fn registry_vendor_is_specific(vendor: &str) -> bool {
    !matches!(
        vendor.to_ascii_lowercase().as_str(),
        "classes"
            | "policies"
            | "clients"
            | "registeredapplications"
            | "odbc"
            | "wow6432node"
            | "system"
            | "services"
            | "internet explorer"
            | "microsoft corporation"
            | "microsoft windows"
            | "windows clean"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::registry::{Hive, Key, View};

    struct Fixture {
        vendor: String,
        root: String,
        executable: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let vendor = format!("WindowsCleanDisposable{}_{nonce}", std::process::id());
            Self {
                root: format!(r"HKCU\Software\{vendor}"),
                vendor,
                executable: system_directory().unwrap().join("reg.exe"),
            }
        }

        fn reg(&self, action: &str, child: &str, args: &[&str]) -> bool {
            let key = if child.is_empty() {
                self.root.clone()
            } else {
                format!(r"{}\{child}", self.root)
            };
            Command::new(&self.executable)
                .arg(action)
                .arg(key)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.reg("delete", "", &["/f", "/reg:64"]);
        }
    }

    #[test]
    #[ignore = "creates a disposable HKCU key and verifies its backup and scoped deletion"]
    fn backs_up_and_removes_only_the_selected_registry_leaf() {
        let fixture = Fixture::new();
        let arguments = ["/v", "Fixture", "/d", "keepable-value", "/f", "/reg:64"];
        assert!(fixture.reg("add", "ExampleApp", &arguments));
        assert!(fixture.reg("add", "Sibling", &arguments));
        let stamp = user_settings_stamp(&fixture.vendor, "ExampleApp")
            .unwrap()
            .unwrap();
        let settings = Settings {
            vendor: fixture.vendor.clone(),
            app: "ExampleApp".into(),
            stamp,
        };
        let backup = settings.remove().unwrap();
        let bytes = std::fs::read(&backup).unwrap();
        let units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert!(String::from_utf16_lossy(&units).contains("keepable-value"));
        assert!(
            Key::open(
                Hive::User,
                View::Native64,
                &format!(r"Software\{}\ExampleApp", fixture.vendor)
            )
            .unwrap()
            .is_none()
        );
        assert!(
            user_settings_stamp(&fixture.vendor, "Sibling")
                .unwrap()
                .is_some()
        );
        std::fs::remove_file(&backup).unwrap();
        std::fs::remove_dir(backup.parent().unwrap()).unwrap();
    }
}
