// Linux implementation of the OS seam (`super::Os`). Moved out of `os.rs` verbatim so the Windows
// port can add its own file beside it without the two touching each other.

use super::Os;
use std::io;
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

pub struct Linux;

/// Session env chromium needs on this desktop (niri/Wayland). Missing any
/// of these is the known cause of zombie-on-launch.
pub const SESSION_ENV: [&str; 4] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
];

/// Pure lookup so it stays unit-testable (callers pass `|k| std::env::var(k).ok()`).
pub fn session_env_missing(lookup: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    SESSION_ENV
        .iter()
        .filter(|k| lookup(k).is_none())
        .copied()
        .collect()
}

impl Os for Linux {
    fn name(&self) -> &'static str {
        "linux"
    }

    /// `#[allow(unsafe_code)]` rationale: `pre_exec` is an `unsafe fn` by
    /// contract (runs after fork in a threaded process); the closure body is
    /// limited to async-signal-safe `prctl`/`setsid` calls.
    #[allow(unsafe_code)]
    fn spawn_detached(&self, cmd: &mut std::process::Command) -> io::Result<u32> {
        let child = unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            })
            .spawn()?
        };
        Ok(child.id())
    }

    /// `#[allow(unsafe_code)]`: same fork-window contract, minus the death
    /// signal — the panel window must outlive daemon restarts.
    #[allow(unsafe_code)]
    fn spawn_detached_session(&self, cmd: &mut std::process::Command) -> io::Result<u32> {
        let child = unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            })
            .spawn()?
        };
        Ok(child.id())
    }

    /// `#[allow(unsafe_code)]`: bare kill(2) — the process was spawned
    /// detached on purpose (the daemon must not reap it), so std offers no
    /// handle; signalling by pid is the contract.
    #[allow(unsafe_code)]
    fn terminate(&self, pid: u32) -> io::Result<()> {
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// `/proc`-backed liveness. A zombie (exited, unreaped child of skiffd)
    /// is DEAD: its pid answers `kill(pid, 0)` but the instance is gone —
    /// exactly the false positive that made /open join dead instances.
    fn pid_alive(&self, pid: u32) -> Option<bool> {
        match std::fs::read(format!("/proc/{pid}/stat")) {
            Ok(stat) => {
                // `comm` is parenthesized and may contain spaces or ')'; the
                // state field is the first token after the LAST ')'.
                Some(match stat.rsplit(|b| *b == b')').next() {
                    Some(rest) if rest.len() > 2 => rest[1] != b'Z',
                    _ => false,
                })
            }
            Err(_) => Some(false),
        }
    }

    fn cmdline(&self, pid: u32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/cmdline")).ok()
    }

    fn session_env_gaps(&self) -> Vec<&'static str> {
        session_env_missing(|k| std::env::var(k).ok())
    }

    /// `#[allow(unsafe_code)]` rationale: flock(2) — std exposes no
    /// advisory-lock wrapper.
    #[allow(unsafe_code)]
    fn lock_path(&self, path: &Path, what: &str) -> Result<std::fs::File, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let file = std::fs::File::options()
            .create(true)
            .write(true)
            .truncate(true) // lock file is a name-only artifact
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Err(what.to_string());
        }
        Ok(file)
    }

    /// Data directory layout: `SKIFF_HOME` overrides (tests), else
    /// `~/.local/share/skiff` — the root the fjall store and profiles live under.
    ///
    /// Fallible because the fallback IS the environment: a session with neither
    /// variable set has no data directory to name, and inventing one (cwd,
    /// /tmp) would scatter state instead of reporting the gap.
    fn data_dir(&self) -> Result<PathBuf, String> {
        if let Some(v) = std::env::var_os("SKIFF_HOME") {
            return Ok(PathBuf::from(v));
        }
        let home = std::env::var_os("HOME").ok_or_else(|| {
            "neither SKIFF_HOME nor HOME is set: no data directory".to_string()
        })?;
        Ok(PathBuf::from(home).join(".local/share/skiff"))
    }

    fn config_dir(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/skiff"))
    }

    fn browser(&self) -> &'static str {
        "chromium"
    }

    /// `wl-copy` on Wayland, else `xclip`/`xsel` under X11. The helpers fork and serve the selection
    /// themselves; each accepts the text on stdin and exits once the selection is owned.
    fn set_clipboard(&self, text: &str) -> Result<(), String> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut tries: Vec<(&str, &[&str])> = Vec::new();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            tries.push(("wl-copy", &[]));
        }
        if std::env::var_os("DISPLAY").is_some() {
            tries.push(("xclip", &["-selection", "clipboard"]));
            tries.push(("xsel", &["--clipboard", "--input"]));
        }
        if tries.is_empty() {
            tries.push(("wl-copy", &[]));
        }
        let mut errors = Vec::new();
        for (program, args) in tries {
            // stdout/stderr are null and only the direct child is waited on: `wl-copy` forks a
            // long-lived server for the selection, and inheriting a pipe here would hang
            // `wait_with_output` until some later copy replaces the selection.
            let child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(e) => {
                    errors.push(format!("{program}: {e}"));
                    continue;
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(e) = stdin.write_all(text.as_bytes()) {
                    let _ = child.kill();
                    errors.push(format!("{program} stdin: {e}"));
                    continue;
                }
            }
            match child.wait() {
                Ok(status) if status.success() => return Ok(()),
                Ok(status) => errors.push(format!("{program}: exited with {status}")),
                Err(e) => errors.push(format!("{program}: {e}")),
            }
        }
        Err(format!("clipboard: {}", errors.join("; ")))
    }

    /// SIGTERM is what systemd sends; a terminal Ctrl-C arrives as SIGINT,
    /// so both are waited for (whichever comes first ends the daemon).
    fn shutdown_signal(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async {
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(mut sigterm) => {
                    sigterm.recv().await;
                }
                Err(e) => {
                    eprintln!("[skiffd] signal handler: {e}");
                    let _ = tokio::signal::ctrl_c().await;
                }
            }
        })
    }
}
