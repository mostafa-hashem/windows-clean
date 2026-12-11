use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=windows-clean=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=windows-clean=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' \
             publicKeyToken='6595b64144ccf1df' language='*'"
        );
        println!("cargo:rerun-if-changed=assets/windows-clean.ico");
        println!("cargo:rerun-if-changed=assets/windows-clean.rc");
        println!("cargo:rerun-if-env-changed=RC");
        println!("cargo:rerun-if-env-changed=WindowsSdkVerBinPath");
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("windows-clean.res");
        let compiler = resource_compiler()
            .expect("Install the Windows SDK resource compiler or set RC to its path");
        let result = Command::new(compiler)
            .current_dir(PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets"))
            .args(["/nologo", "/fo"])
            .arg(&output)
            .arg("windows-clean.rc")
            .status()
            .expect("Run the Windows resource compiler");
        assert!(
            result.success(),
            "Could not compile the Windows Clean icon resource"
        );
        println!("cargo:rustc-link-arg={}", output.display());
    }
}

fn resource_compiler() -> Option<PathBuf> {
    let architecture = match env::var("HOST").ok()?.split('-').next()? {
        "aarch64" => "arm64",
        "i686" => "x86",
        _ => "x64",
    };
    if let Some(compiler) = env::var_os("RC") {
        return Some(compiler.into());
    }
    if let Some(compiler) = env::var_os("PATH")
        .into_iter()
        .flat_map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .map(|root| root.join("rc.exe"))
        .find(|file| file.is_file())
    {
        return Some(compiler);
    }
    let under = |root: &Path| root.join(architecture).join("rc.exe");
    if let Some(root) = env::var_os("WindowsSdkVerBinPath") {
        let compiler = under(Path::new(&root));
        if compiler.is_file() {
            return Some(compiler);
        }
    }
    PathBuf::from(env::var_os("ProgramFiles(x86)")?)
        .join(r"Windows Kits\10\bin")
        .read_dir()
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| under(&entry.path()))
        .filter(|file| file.is_file())
        .max()
}
