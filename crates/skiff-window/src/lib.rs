//! The window layer: CEF's object graph, its handlers, and the browsers skiffd owns.
//!
//! First slice (2026-12-14): CEF boots inside `skiffd`. Two entry points, checked by compiling and by
//! running rather than by reading the bindings:
//!
//! - [`execute`] diverts CEF's own subprocesses (`--type=renderer`, `gpu-process`, …) at the very top
//!   of `main`. CEF re-executes this binary for each child, and every child must leave through here
//!   before the daemon opens a store or binds a socket.
//! - [`boot`] builds `Settings` (paths inside the distribution the sys crate downloaded, a cache
//!   directory, no sandbox in a dev build) and enters the message loop.
//!
//! The command line is ours, not `cef::args::Args`'s: CEF's switches have to be appended before
//! `execute_process`, and this cef-rs release leaves `_cef_app_t.size` at zero when it builds an app
//! through `wrap_app!`, so libcef aborts with `CefApp_0_CToCpp called with invalid version -1` the
//! moment it is handed one. Building `MainArgs` ourselves is both smaller and the only way to switch
//! Ozone to Wayland without an app object.
//!
//! What is **not** here yet, and why: a CEF Views window cannot be created from these bindings —
//! `Window` and `BrowserView` exist as wrappers, but no `cef_window_create_top_level` is exposed. cef-rs
//! expects the embedder to own the native window and hand CEF a child handle
//! (`WindowInfo::set_as_child(parent, bounds)`), so the next slice brings a windowing crate (winit) to
//! own the frame and lets the browser render into it. Keys reach the browser through that window, which
//! is where `OnPreKeyEvent` is settled — not guessed at here.

use std::ffi::CString;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

/// `argv` handed to CEF, with the switches this process needs.
///
/// The strings are kept alive in the same struct as the pointer array that points at them: CEF keeps
/// the pointer for the life of the process, so dropping either half early is a use-after-free that
/// would show up as a garbled switch much later.
struct MainArgs {
    _strings: Vec<CString>,
    pointers: Vec<*mut c_char>,
    main: cef::MainArgs,
}

impl MainArgs {
    fn new() -> Self {
        let mut strings: Vec<CString> = std::env::args()
            .map(|a| CString::new(a).unwrap_or_default())
            .collect();
        // This session is Wayland and CEF's Ozone layer defaults to X11, where it exits with
        // "Missing X server or $DISPLAY" before any window exists. A switch appended here is seen by
        // every child too, because children are this binary re-executed with their own `--type=…`.
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            strings.push(CString::new("--ozone-platform=wayland").unwrap_or_default());
        }
        let mut pointers: Vec<*mut c_char> = strings
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .collect();
        let main = cef::MainArgs {
            argc: pointers.len() as i32,
            argv: pointers.as_mut_ptr(),
        };
        Self { _strings: strings, pointers, main }
    }

    fn as_ref(&self) -> &cef::MainArgs {
        &self.main
    }
}

/// CEF's own convention: `execute_process` returns -1 in the process that must continue as the
/// browser process, and anything else is a subprocess's exit code, which `main` returns verbatim.
pub fn execute() -> Option<i32> {
    let args = MainArgs::new();
    let code = cef::execute_process(Some(args.as_ref()), None, std::ptr::null_mut());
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
    settings.log_file = cef_path(&cache_dir.join("cef.log"));

    let args = MainArgs::new();
    let code = cef::initialize(Some(args.as_ref()), Some(&settings), None, std::ptr::null_mut());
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
