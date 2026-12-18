//! The window-manager seam: list windows and focus one.
//!
//! Layout, placement, workspaces and column widths belong to the compositor and to the reader's
//! hands: skiff opens one OS window per instance (main + sidecars), the WM tiles them, and nothing
//! here computes geometry or moves anything between workspaces. What is left is the one question the
//! browser cannot answer about itself: which of the compositor's windows is this skiff window
//! instance, so it can be raised when the reader jumps to a page that lives there.
//!
//! The instance number is in the window title (`skiff` for main, `skiff N` for sidecar N), because a
//! CEF window under XWayland has no `app_id` and its `pid` is xwayland-satellite rather than the
//! browser process — the title is the only field both sides control.
//!
//! A missing backend is survivable: without one every call answers `Err`, and the browser falls back
//! to CEF's own `bring_to_top`/`activate` (which covers X11, macOS and Windows).

use std::path::PathBuf;

/// A window as the WM numbers it. Opaque on purpose.
pub type WmId = u64;

/// One compositor window: the identity fields the raise seam matches on.
#[derive(Clone, Debug, PartialEq)]
pub struct WmWindow {
    pub id: WmId,
    pub pid: u32,
    pub title: String,
    pub focused: bool,
}

/// Which compositor window is the skiff instance titled `title`.
///
/// The title carries the instance number, so an exact title is the identity; the pid is only a
/// tie-breaker (two windows with one title should not happen, and `None` beats focusing the wrong
/// one).
pub fn pick_window<'a>(windows: &'a [WmWindow], title: &str, pid: u32) -> Option<&'a WmWindow> {
    let titled: Vec<&WmWindow> = windows.iter().filter(|w| w.title == title).collect();
    if let Some(w) = titled.iter().find(|w| w.pid == pid) {
        return Some(*w);
    }
    match titled.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// `Send` is a supertrait because the seam is called from the browser process's IPC listener thread.
pub trait Wm: Send {
    fn name(&self) -> &'static str;
    /// The compositor's windows.
    fn windows(&mut self) -> Result<Vec<WmWindow>, String>;
    /// Focus one window.
    fn focus(&mut self, win: WmId) -> Result<(), String>;
    /// Focus the window whose title is `title`. Returns the id it focused.
    fn raise(&mut self, title: &str, pid: u32) -> Result<WmId, String> {
        let windows = self.windows()?;
        let target = pick_window(&windows, title, pid)
            .ok_or_else(|| format!("no window titled {title:?}"))?;
        let id = target.id;
        self.focus(id)?;
        Ok(id)
    }
}

// ---- niri ----

pub struct Niri {
    socket: Option<PathBuf>,
}

impl Niri {
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self { socket }
    }

    fn run(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        let mut cmd = std::process::Command::new("niri");
        cmd.arg("msg");
        cmd.args(args);
        if let Some(sock) = &self.socket {
            cmd.env("NIRI_SOCKET", sock);
        }
        cmd.output()
    }

    fn read(&self, args: &[&str]) -> Result<serde_json::Value, String> {
        let out = self.run(args).map_err(|e| format!("niri {args:?}: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "niri {args:?}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("niri {args:?} json: {e}"))
    }

    fn action(&self, args: &[&str]) -> Result<(), String> {
        let argv: Vec<&str> = std::iter::once("action")
            .chain(args.iter().copied())
            .collect();
        let out = self.run(&argv).map_err(|e| format!("niri action: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "niri action: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    /// The niri → neutral mapping, kept pure so it is testable without a compositor.
    pub fn map_windows(windows: &serde_json::Value) -> Vec<WmWindow> {
        windows
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|w| {
                        Some(WmWindow {
                            id: w["id"].as_u64()?,
                            pid: w["pid"].as_u64()? as u32,
                            title: w["title"].as_str().unwrap_or_default().to_string(),
                            focused: w["is_focused"].as_bool() == Some(true),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Wm for Niri {
    fn name(&self) -> &'static str {
        "niri"
    }

    fn windows(&mut self) -> Result<Vec<WmWindow>, String> {
        let windows = self.read(&["-j", "windows"])?;
        Ok(Self::map_windows(&windows))
    }

    fn focus(&mut self, win: WmId) -> Result<(), String> {
        self.action(&["focus-window", "--id", &win.to_string()])
    }
}

// ---- no backend ----

/// Every call fails and says why. The browser keeps working: CEF's own activation is the fallback.
pub struct NoWm;

impl Wm for NoWm {
    fn name(&self) -> &'static str {
        "none"
    }

    fn windows(&mut self) -> Result<Vec<WmWindow>, String> {
        Err("no window-manager backend: window raising is unavailable here".into())
    }

    fn focus(&mut self, _win: WmId) -> Result<(), String> {
        self.windows().map(|_| ())
    }
}

/// `NIRI_SOCKET`: env wins, else scan `/run/user/<uid>/niri*.sock` (a session started from a service
/// has no env to inherit it from).
#[cfg(target_os = "linux")]
pub fn niri_socket() -> Option<PathBuf> {
    if let Ok(sock) = std::env::var("NIRI_SOCKET")
        && !sock.is_empty()
    {
        return Some(PathBuf::from(sock));
    }
    let uid = std::fs::read_dir("/run/user").ok()?;
    for entry in uid.flatten() {
        let dir = entry.path();
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for f in files.flatten() {
            let name = f.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("niri") && name.ends_with(".sock") {
                return Some(f.path());
            }
        }
    }
    None
}

/// Pick a backend once, at startup: what the compositor leaves on the filesystem/env, not a config knob.
pub fn detect() -> Box<dyn Wm> {
    #[cfg(target_os = "linux")]
    if let Some(sock) = niri_socket() {
        return Box::new(Niri::new(Some(sock)));
    }
    Box::new(NoWm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn niri_maps_windows_to_the_neutral_shape() {
        let rows = json!([
            {"id": 7, "pid": 4242, "title": "skiff 1 — Example Domain", "is_focused": true},
            {"id": 8, "pid": 4242, "title": "skiff — Another", "is_focused": false},
        ]);
        let windows = Niri::map_windows(&rows);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, 7);
        assert_eq!(windows[0].title, "skiff 1 — Example Domain");
        assert!(windows[0].focused);
        assert!(!windows[1].focused);
    }

    #[test]
    fn the_title_is_the_instance_identity() {
        let windows = vec![
            WmWindow {
                id: 1,
                pid: 7,
                title: "skiff — A".into(),
                focused: false,
            },
            WmWindow {
                id: 2,
                pid: 7,
                title: "skiff 1 — A".into(),
                focused: true,
            },
        ];
        assert_eq!(pick_window(&windows, "skiff 1 — A", 7).unwrap().id, 2);
        assert_eq!(pick_window(&windows, "skiff — A", 7).unwrap().id, 1);
        assert!(pick_window(&windows, "skiff 2 — A", 7).is_none());
    }

    #[test]
    fn duplicate_titles_prefer_the_pid_and_otherwise_refuse() {
        let windows = vec![
            WmWindow {
                id: 1,
                pid: 7,
                title: "skiff — A".into(),
                focused: false,
            },
            WmWindow {
                id: 2,
                pid: 9,
                title: "skiff — A".into(),
                focused: true,
            },
        ];
        assert_eq!(pick_window(&windows, "skiff — A", 9).unwrap().id, 2);
        assert!(pick_window(&windows, "skiff — A", 5).is_none());
    }

    #[test]
    fn no_backend_answers_in_words() {
        let mut none = NoWm;
        assert_eq!(none.name(), "none");
        let err = none.windows().unwrap_err();
        assert!(err.contains("no window-manager backend"), "{err}");
        assert!(none.focus(1).is_err());
    }

    #[test]
    fn detect_never_panics_and_names_itself() {
        let wm = detect();
        assert!(["niri", "none"].contains(&wm.name()));
    }
}
