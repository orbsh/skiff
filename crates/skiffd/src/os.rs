//! The operating-system seam: process control, the singleton lock, the on-disk
//! layout and the browser binary, said in our words.
//!
//! The same move as `wm.rs`, one layer lower. Everything here is what differs
//! between a Linux session and anything else: `pre_exec`/`prctl`/`setsid` to
//! make a child die with us, `/proc` to tell a zombie from a live pid and to
//! read a command line, `flock` to keep one daemon, `HOME`-relative paths, and
//! the name of the browser on PATH. Callers keep calling `spawn::…`,
//! `daemon::acquire_lock()` and so on; those are thin delegates now, so a
//! second implementation changes no call site.
//!
//! Implementations live in their own files:
//!
//! - `os/linux.rs` — the only complete one.
//! - `os/windows.rs` — the Windows port's file: std-backed parts are filled in, the Win32-FFI hooks
//!   are stubs with the API each one wants written beside them. `docs/WINDOWS.md` is its map.
//!
//! Until a module exists for a target, `Unsupported` answers every call with a sentence rather than
//! pretending.

use std::io;
use std::path::{Path, PathBuf};

/// What the daemon needs from the OS. `Send` for the same reason as `wm::Wm`:
/// the verb surface runs in spawned tasks.
pub trait Os: Send {
    fn name(&self) -> &'static str;

    /// Spawn a child that dies with the daemon where the OS can express it.
    /// Returns the child pid; the caller does the journal line.
    fn spawn_detached(&self, cmd: &mut std::process::Command) -> io::Result<u32>;

    /// Spawn a child that must OUTLIVE the daemon (the console panel).
    fn spawn_detached_session(&self, cmd: &mut std::process::Command) -> io::Result<u32>;

    /// Ask a process to go away (SIGTERM; TerminateProcess on Windows).
    fn terminate(&self, pid: u32) -> io::Result<()>;

    /// `None` where the OS cannot answer: an unknown pid is then treated as
    /// gone by the callers, which is the conservative reading for a lock file.
    fn pid_alive(&self, pid: u32) -> Option<bool>;

    /// Raw command line, NUL-separated where the OS does that; the matching
    /// stays in `spawn::cmdline_has` so every platform shares one rule.
    fn cmdline(&self, pid: u32) -> Option<Vec<u8>>;

    /// Session environment a browser needs on this desktop, missing names
    /// only. Empty where the concept does not exist.
    fn session_env_gaps(&self) -> Vec<&'static str>;

    /// Hold an exclusive lock on `<dir>/skiffd.lock`; dropping the handle releases it. The lock FILE is a
    /// name-only artifact.
    fn lock_singleton(&self, dir: &Path) -> Result<std::fs::File, String> {
        self.lock_path(&dir.join("skiffd.lock"), "another daemon is already running")
    }

    /// Hold an exclusive lock on `path` — the same advisory lock, at a name the caller chooses, because a
    /// session has more than one thing that must be alone: the daemon (`skiffd.lock`) and the browser
    /// process (`browser.lock`). `what` is the sentence a second holder gets.
    fn lock_path(&self, path: &Path, what: &str) -> Result<std::fs::File, String>;

    /// `SKIFF_HOME` override, else the platform's data root.
    fn data_dir(&self) -> Result<PathBuf, String>;

    /// Where per-user config lives (`~/.config/skiff`), without the file name.
    fn config_dir(&self) -> Option<PathBuf>;

    /// Program name/path of the browser to launch.
    fn browser(&self) -> &'static str;

    /// Resolves when the OS asks the daemon to stop: SIGTERM under a supervisor
    /// on Linux, console close elsewhere. Boxed because a trait with an `async
    /// fn` is not usable as `dyn Os`.
    fn shutdown_signal(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

    /// Write `text` to the system clipboard. The browser process's `yy`/`yt` use this instead of
    /// a page-side copy: the keypress never grants the page a user activation, and strict-CSP
    /// pages may refuse injected copy scripts.
    fn set_clipboard(&self, _text: &str) -> Result<(), String> {
        Err(unsupported("clipboard"))
    }
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{SESSION_ENV, session_env_missing};

// ---- no implementation ----

/// Every call answers in words. The daemon still starts; what it cannot do is
/// spawn, lock, or kill.
pub struct Unsupported;

fn unsupported(what: &str) -> String {
    format!("this OS has no skiff implementation yet ({what}): see os.rs")
}

impl Os for Unsupported {
    fn name(&self) -> &'static str {
        "unsupported"
    }

    fn spawn_detached(&self, _cmd: &mut std::process::Command) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            unsupported("spawn"),
        ))
    }

    fn spawn_detached_session(&self, _cmd: &mut std::process::Command) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            unsupported("spawn"),
        ))
    }

    fn terminate(&self, _pid: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            unsupported("terminate"),
        ))
    }

    fn pid_alive(&self, _pid: u32) -> Option<bool> {
        None
    }

    fn cmdline(&self, _pid: u32) -> Option<Vec<u8>> {
        None
    }

    fn session_env_gaps(&self) -> Vec<&'static str> {
        Vec::new()
    }

    fn lock_path(&self, _path: &Path, _what: &str) -> Result<std::fs::File, String> {
        Err(unsupported("singleton lock"))
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        Err(unsupported("data directory"))
    }

    fn config_dir(&self) -> Option<PathBuf> {
        None
    }

    fn browser(&self) -> &'static str {
        "chromium"
    }

    fn shutdown_signal(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async {
            let _ = tokio::signal::ctrl_c().await;
        })
    }
}

/// The one instance, picked by compilation target. Not a config knob: the OS is
/// not a preference, and a binary that was built for one cannot become the other.
pub fn platform() -> &'static dyn Os {
    #[cfg(target_os = "linux")]
    {
        static LINUX: linux::Linux = linux::Linux;
        &LINUX
    }
    #[cfg(windows)]
    {
        static WINDOWS: windows::WindowsOs = windows::WindowsOs;
        &WINDOWS
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        static NONE: Unsupported = Unsupported;
        &NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_platform_names_itself_and_answers_for_its_os() {
        let os = platform();
        assert!(["linux", "windows", "unsupported"].contains(&os.name()));
        // every platform can name a browser; the others may refuse the rest
        assert!(!os.browser().is_empty());
    }

    #[test]
    fn unsupported_answers_in_words_and_supports_nothing() {
        let os = Unsupported;
        assert_eq!(os.name(), "unsupported");
        assert_eq!(os.pid_alive(1), None, "cannot tell is not the same as dead");
        assert_eq!(os.cmdline(1), None);
        assert!(os.session_env_gaps().is_empty());
        let e = os.data_dir().unwrap_err();
        assert!(e.contains("no skiff implementation"), "{e}");
        assert!(os.lock_singleton(Path::new("/tmp")).is_err());
        let mut cmd = std::process::Command::new("/bin/true");
        assert!(os.spawn_detached(&mut cmd).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_reads_its_own_proc_entry_and_locks_a_file() {
        let os = linux::Linux;
        assert_eq!(os.name(), "linux");
        assert_eq!(os.pid_alive(std::process::id()), Some(true));
        let raw = os
            .cmdline(std::process::id())
            .expect("own cmdline is readable");
        assert!(!raw.is_empty());
        let dir = std::env::temp_dir().join(format!("skiff-os-lock-{}", std::process::id()));
        let held = os.lock_singleton(&dir).expect("first lock wins");
        let second = os.lock_singleton(&dir);
        assert!(second.is_err(), "a second daemon must not take the lock");
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
