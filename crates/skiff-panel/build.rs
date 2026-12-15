//! Build metadata for the about surface.
//!
//! The git commands run here, on the host, and their answers become `rustc-env`
//! constants for the wasm build. A proc macro could also shell out to git, but a
//! proc macro is expanded only when its invocation is compiled and has no way to
//! tell cargo that `.git/HEAD` or the branch ref changed; `cargo:rerun-if-changed`
//! on those files is what makes the constants follow new commits. Builds outside a
//! checkout (a packaged source tree with no `.git`) simply get empty metadata.
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let root = manifest
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or(manifest);
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };

    let git_dir = git(&["rev-parse", "--absolute-git-dir"])
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".git"));
    println!("cargo:rerun-if-changed={}", git_dir.join("HEAD").display());
    println!("cargo:rerun-if-changed={}", git_dir.join("packed-refs").display());
    if let Ok(head) = fs::read_to_string(git_dir.join("HEAD")) {
        if let Some(reference) = head.strip_prefix("ref: ") {
            println!(
                "cargo:rerun-if-changed={}",
                git_dir.join(reference.trim()).display()
            );
        }
    }

    let sha = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let subject = git(&["log", "-1", "--format=%s", "HEAD"]).unwrap_or_default();
    let dirty = git(&["status", "--porcelain"])
        .map(|s| (!s.is_empty()).to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=SKIFF_GIT_SHA={sha}");
    println!("cargo:rustc-env=SKIFF_GIT_SUBJECT={subject}");
    println!("cargo:rustc-env=SKIFF_GIT_DIRTY={dirty}");
}
