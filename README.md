# Windows Clean

Windows Clean is a native Rust uninstaller for Windows 10 and 11. The current release target is Windows x64. Desktop programs are read from the current user's and machine's uninstall registrations. Removable Microsoft Store and MSIX packages are listed for the current account.

## Run

Open **windows-clean.exe**. Search by app name or publisher, or filter the list to desktop or Store apps. Select an app, choose **Uninstall app**, and confirm in the details panel. The app opens the registered desktop uninstaller or asks Windows to remove the selected Store package. Entries with an unsupported removal command open Windows Settings.

Press **Ctrl+F** to search, **F5** to refresh, and **Esc** to cancel a confirmation. Interface motion follows the Windows animation setting. High-contrast mode uses Windows system colors.

The installed-app list loads original artwork from Windows uninstall registrations, desktop shortcuts, matching executables, and Store package assets. Entries without identifiable artwork leave the icon space empty.

After Windows confirms desktop removal, check the leftover rows you want to remove. Each row shows its category and full path. Choose **Remove selected** and confirm, or select **Finish** to leave the remaining items in place. Files use Windows' Recycle Bin operation. Windows can show a separate prompt if a file is too large to recycle. The app displays the location of any registry backup it created.

For BlueStacks 4 and 5, the review can show the remaining Android instance data as a separate choice. This includes the local Android apps and their data inside that instance storage. Windows Clean checks the standard profile location and looks for recognizable BlueStacks data at paths registered before uninstall. BlueStacks X and BlueStacks Services can have their own Windows entries. [BlueStacks backup and storage documentation](https://support.bluestacks.com/hc/en-us/articles/360059480692-How-to-backup-and-restore-data-on-BlueStacks-5)

## Cleanup coverage

- App-specific install folders and matches in ProgramData and the current account's AppData folders. The review separates recognizable cache directories from adjacent data.
- Desktop and Start menu shortcuts with a stored target inside a recognized installation folder.
- Leaf keys in the current user's Registry when both the publisher and app match an exact key path and no matching desktop app remains. Each selected key requires a .reg backup before removal.

The vendor uninstaller may remove its own files or data before review. Store package data follows Windows package removal behavior. Review covers recognized locations and includes readable leftovers that pass ownership and filesystem checks. Portable apps without a Windows registration, unknown locations, other users' data, shared components, Windows-managed data, and linked directories are outside the cleanup scope. If an uninstaller requires a reboot or leaves its registration behind, this release ends the removal flow before cleanup.

## Build and verify

Use a Windows Rust stable toolchain with the MSVC linker and Windows SDK. The application builds without third-party Rust crates.

~~~powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
~~~

The executable is at **target/release/windows-clean.exe**. The smoke tests read live registrations, uninstall a disposable desktop registration, and exercise cleanup with a disposable cache folder and Registry key.

The Windows SDK resource compiler embeds the icon from **assets/windows-clean.ico**. The editable generator **assets/render-logo.ps1** also produces the PNG logo.

~~~powershell
cargo test -- --ignored
~~~

BlueStacks coverage uses disposable instance disks and simulated local data. The MSIX script test uses in-memory package records in a separate PowerShell process. Verification with a real BlueStacks installation and a real Store download requires a disposable Windows guest. BlueStacks also needs virtualization support inside the guest. [BlueStacks system requirements](https://support.bluestacks.com/hc/en-us/articles/4415238471053-System-requirements-for-BlueStacks-5-on-Hyper-V-enabled-Windows-10-and-11)
