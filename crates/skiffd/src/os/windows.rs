// Windows implementation of the OS seam (`super::Os`).
//!
//! **Written blind (2026-12-17, on Linux) — the Windows debugging agent owns this file.** The parts
//! that std can express are here; the Win32-FFI parts carry a clear `Unsupported` error and the
//! API each one wants, so the daemon compiles and fails loudly instead of misbehaving. Read
//! docs/WINDOWS.md first — it lists the order to fill these in and what each hook is protecting.
//!
//! Suggested mapping (all need `windows-sys` or `windows` under
//! `[target.'cfg(windows)'.dependencies]` in crates/skiffd/Cargo.toml):
//!
//! - `spawn_detached`: Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (child dies with the
//!   daemon) — replaces `PR_SET_PDEATHSIG`. `CREATE_NEW_PROCESS_GROUP` is already passed via std's
//!   `CommandExt::creation_flags`.
//! - `spawn_detached_session`: `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` — the console panel
//!   must outlive daemon restarts.
//! - `terminate(pid)`: `OpenProcess(PROCESS_TERMINATE)` + `TerminateProcess`.
//! - `pid_alive(pid)`: `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess` ==
//!   `STILL_ACTIVE`; `None` when access is denied (unknown, not dead).
//! - `cmdline(pid)`: `NtQueryInformationProcess`+`ReadProcessMemory` (PEB) or WMI `Win32_Process`.
//!   Used by the extension/runner supervision code to recognise its own children.
//! - `lock_path`: `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK|LOCKFILE_FAIL_IMMEDIATELY)` on a std `File`
//!   opened with read/write; keep the `File` alive (dropping releases the lock). Return `Err(what)`
//!   when the lock is held — that exact sentence is what a second daemon prints.

use super::Os;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

/// `CREATE_NEW_PROCESS_GROUP` — a console child that does not share our Ctrl-C.
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// `DETACHED_PROCESS` — no console at all (the panel window).
const DETACHED_PROCESS: u32 = 0x0000_0008;

pub struct WindowsOs;

impl Os for WindowsOs {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn spawn_detached(&self, cmd: &mut std::process::Command) -> io::Result<u32> {
        // TODO(docs/WINDOWS.md): put the child in a kill-on-close Job Object.
        let child = cmd.creation_flags(CREATE_NEW_PROCESS_GROUP).spawn()?;
        Ok(child.id())
    }

    fn spawn_detached_session(&self, cmd: &mut std::process::Command) -> io::Result<u32> {
        let child = cmd
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()?;
        Ok(child.id())
    }

    fn terminate(&self, _pid: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "windows terminate is not implemented yet (OpenProcess + TerminateProcess): docs/WINDOWS.md",
        ))
    }

    fn pid_alive(&self, _pid: u32) -> Option<bool> {
        // Unknown rather than dead: callers treat None as conservative.
        None
    }

    fn cmdline(&self, _pid: u32) -> Option<Vec<u8>> {
        None
    }

    fn session_env_gaps(&self) -> Vec<&'static str> {
        Vec::new()
    }

    fn lock_path(&self, _path: &Path, _what: &str) -> Result<std::fs::File, String> {
        Err("windows lock_path is not implemented yet (LockFileEx): docs/WINDOWS.md".to_string())
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        if let Some(v) = std::env::var_os("SKIFF_HOME") {
            return Ok(PathBuf::from(v));
        }
        let root = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| {
                "neither SKIFF_HOME nor LOCALAPPDATA/USERPROFILE is set: no data directory".to_string()
            })?;
        Ok(PathBuf::from(root).join("skiff"))
    }

    fn config_dir(&self) -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("skiff"))
    }

    fn browser(&self) -> &'static str {
        "chrome.exe"
    }

    /// `clip.exe` is the one text clipboard writer every Windows install carries; it reads the text
    /// from stdin. (Win32 `OpenClipboard` + `SetClipboardData(CF_UNICODETEXT)` is the path to take
    /// when the Windows port owns FFI bindings: `clip.exe` goes through the console code page and
    /// can mangle non-ASCII.)
    fn set_clipboard(&self, text: &str) -> Result<(), String> {
        use std::io::Write;
        let mut child = std::process::Command::new("clip")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("clip: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("clip stdin: {e}"))?;
        }
        let status = child.wait().map_err(|e| format!("clip wait: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("clip exited with {status}"))
        }
    }

    fn shutdown_signal(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async {
            let _ = tokio::signal::ctrl_c().await;
        })
    }
}
