//! Links the one C symbol libcef calls back into: `cef_api_version()`.
//!
//! The distribution's own headers say which API version it speaks (`CEF_API_VERSION_LAST`); the C
//! shim answers with that number, and the binary exports it because libcef resolves the symbol at
//! run time. Without this, every object skiff hands CEF is rejected with "called with invalid
//! version -1" — see `src/api_version.c`.

use std::path::{Path, PathBuf};

fn main() -> Result<(), String> {
    println!("cargo::rerun-if-env-changed=CEF_PATH");
    println!("cargo::rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    println!("cargo::rerun-if-changed=src/api_version.c");

    // Since CEF 133 libcef asks the client binary for `cef_api_version()`. On Linux nothing else
    // provides it (cef-dll-sys links the distribution without compiling libcef_dll_wrapper), so the
    // shim below is compiled and exported from the executable. Windows/macOS get the symbol from the
    // wrapper the cef crate builds, and `-Wl,--export-dynamic` is a GNU ld flag anyway — leave the
    // shim to Linux and let the Windows port verify the symbol resolves there (docs/WINDOWS.md).
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "linux" {
        println!(
            "cargo:warning=skiffd: cef_api_version shim is Linux-only; target {target_os} takes the symbol from libcef_dll_wrapper"
        );
        return Ok(());
    }

    let version = match dist_dir().and_then(|dir| api_version_last(&dir)) {
        Ok(v) => v,
        Err(_) if std::env::var_os("CARGO_FEATURE_WINDOW").is_none() => {
            // A build without the window feature never loads libcef, so a missing distribution is fine.
            return Ok(());
        }
        Err(e) => {
            return Err(format!(
                "skiffd: {e}\nThe window feature needs CEF: run this build inside the project's dev shell (`nix develop`), which exports CEF_PATH."
            ));
        }
    };

    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR: {e}"))?);
    let object = out.join("api_version.o");
    let status = std::process::Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .arg("-c")
        .arg(format!("-DCEF_API_VERSION_LAST_VALUE={version}"))
        .arg("-o")
        .arg(&object)
        .arg("src/api_version.c")
        .status();
    match status {
        Ok(s) if s.success() => {}
        other => {
            println!("cargo:warning=skiffd: cc failed for api_version.c ({other:?})");
            return Ok(());
        }
    }

    println!("cargo::rustc-link-arg-bins={}", object.display());
    // The symbol has to be visible to libcef, which looks it up in the executable's dynamic table.
    println!("cargo::rustc-link-arg-bins=-Wl,--export-dynamic");
    println!("cargo:warning=skiffd: CEF_API_VERSION {version} linked into the binary");
    Ok(())
}

fn dist_dir() -> Result<PathBuf, String> {
    let root = std::env::var_os("CEF_PATH")
        .map(PathBuf::from)
        .ok_or("CEF_PATH is not set")?;
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    let newest = versions.pop().ok_or("no CEF version under CEF_PATH")?;
    for candidate in [
        "cef_linux_x86_64",
        "cef_linux_arm64",
        "cef_macos_x86_64",
        "cef_windows_x86_64",
    ] {
        let dir = newest.join(candidate);
        if dir.join("libcef.so").exists() || dir.join("libcef.dll").exists() {
            return Ok(dir);
        }
    }
    Err(format!(
        "no usable CEF distribution in {}",
        newest.display()
    ))
}

/// `#define CEF_API_VERSION_LAST CEF_API_VERSION_15800` → `15800`.
fn api_version_last(dist: &Path) -> Result<u32, String> {
    let header = dist.join("include").join("cef_api_versions.h");
    let text =
        std::fs::read_to_string(&header).map_err(|e| format!("{}: {e}", header.display()))?;
    text.lines()
        .find_map(|line| {
            line.strip_prefix("#define CEF_API_VERSION_LAST ")
                .map(str::trim)
                .and_then(|v| v.strip_prefix("CEF_API_VERSION_"))
                .and_then(|n| n.parse().ok())
        })
        .ok_or_else(|| format!("no CEF_API_VERSION_LAST in {}", header.display()))
}
