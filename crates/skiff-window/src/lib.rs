//! The window layer: CEF's app object, its handlers, and the browsers skiffd owns.
//!
//! First slice (2026-12-14): CEF boots inside `skiffd`. Two functions, checked by compiling and by
//! running, not by reading the bindings:
//!
//! - [`execute`] diverts CEF's own subprocesses (`--type=renderer`, `gpu-process`, …) at the very top
//!   of `main`. CEF re-executes this binary for each child, and every child must leave through here
//!   before the daemon does anything else — otherwise a renderer opens a second store.
//! - [`boot`] builds `Settings` (paths inside the distribution the sys crate downloaded, a cache
//!   directory, no sandbox for a dev build) and enters the message loop.
//!
//! What is **not** here yet, and why: a CEF Views window cannot be created from these bindings —
//! `Window` and `BrowserView` exist as wrappers, but this version exposes no
//! `cef_window_create_top_level`. cef-rs expects the embedder to own the native window and hand CEF a
//! child handle (`WindowInfo::set_as_child(parent, bounds)`), so the next slice brings a windowing
//! crate (winit) to own the frame and lets the browser render into it. That is also where
//! `OnPreKeyEvent` starts to matter: keys reach the browser through the embedder's window, so the
//! interception point is settled there rather than guessed at here.

use std::path::{Path, PathBuf};

// The generated wrappers (wrap_app! and friends) are #[macro_export] at the crate root; a glob import
// is what brings them into scope.
use cef::*;

// The app object is where CEF asks the embedder to tune its own command line — before any subprocess
// starts, which is why `execute` builds one too.
wrap_app! {
    struct SkiffApp;
    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&cef::CefString>,
            command_line: Option<&mut cef::CommandLine>,
        ) {
            let Some(cmd) = command_line else { return };
            // This session is Wayland. CEF's Ozone layer defaults to X11 and exits with "Missing X
            // server or $DISPLAY" before it ever shows a window, so the switch has to be appended
            // here — the one place CEF consults us while the command line is still mutable.
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                cmd.append_switch_with_value(
                    Some(&cef::CefString::from("ozone-platform")),
                    Some(&cef::CefString::from("wayland")),
                );
            }
        }
    }
}

fn app() -> cef::App {
    SkiffApp::new()
}

/// CEF's own convention: `execute_process` returns -1 in the process that must continue as the
/// browser process, and anything else is a subprocess's exit code, which `main` returns verbatim.
pub fn execute() -> Option<i32> {
    let args = cef::args::Args::new();
    let mut app = app();
    let code = cef::execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if code == -1 { None } else { Some(code) }
}

/// Where the distribution lives: `$CEF_PATH/<version>/cef_linux_x86_64`, the layout `cef-dll-sys`
/// downloads into. Found by looking at what is there instead of hard-coding a version: the version
/// belongs to the crate and moves with it.
fn dist_dir() -> Result<PathBuf, String> {
    let root = std::env::var_os("CEF_PATH")
        .map(PathBuf::from)
        .ok_or("CEF_PATH is not set: no CEF distribution to boot from")?;
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    let newest = versions.pop().ok_or_else(|| format!("{} holds no CEF version", root.display()))?;
    for candidate in
        ["cef_linux_x86_64", "cef_linux_arm64", "cef_macos_x86_64", "cef_windows_x86_64"]
    {
        let dir = newest.join(candidate);
        if dir.join("libcef.so").exists() || dir.join("libcef.dll").exists() {
            return Ok(dir);
        }
    }
    Err(format!("{} holds no usable CEF distribution", newest.display()))
}

fn cef_path(p: &Path) -> cef::CefString {
    cef::CefString::from(p.to_string_lossy().as_ref())
}

/// Boot CEF and run its message loop. Returns when the loop ends (the last window closed).
pub fn boot(cache_dir: &Path) -> Result<(), String> {
    let dist = dist_dir()?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("{}: {e}", cache_dir.display()))?;

    let mut settings = cef::Settings::default();
    // A dev build runs without CEF's setuid sandbox; the packaged build gets it back (PLAN P5).
    settings.no_sandbox = 1;
    settings.browser_subprocess_path = cef_path(&exe);
    settings.resources_dir_path = cef_path(&dist);
    settings.locales_dir_path = cef_path(&dist.join("locales"));
    settings.root_cache_path = cef_path(cache_dir);
    settings.log_severity = cef::LogSeverity::ERROR;
    let log = cache_dir.join("cef.log");
    settings.log_file = cef_path(&log);

    let args = cef::args::Args::new();
    let mut app = app();
    let code = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if code != 1 {
        return Err(format!("cef_initialize returned {code}"));
    }
    cef::run_message_loop();
    cef::shutdown();
    Ok(())
}

/// Whether this build carries the window layer at all. `skiffd` builds without CEF (store, config and
/// socket only); a build with `skiff-window` linked is the one that can open pages.
pub const LINKED: bool = true;
