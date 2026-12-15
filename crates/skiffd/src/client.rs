//! The client half of the daemon's socket: how a process that does not own the store reaches it.
//!
//! `skiffd run` is the store's **only writer** (ADR-0002), and fjall's lock file is what enforces it:
//! a second process that opens `~/.local/share/skiff/store` is told `FjallError: Locked` and dies.
//! That is why nothing but the daemon opens it. A window, the CLI, and `save` when a daemon is up all
//! speak the same newline-JSON protocol over the daemon's socket instead: one request line up, one
//! answer line down.
//!
//! Two shapes live here:
//!
//! - [`call`] — connect, one line, one answer, hang up. The CLI's shape, and a window's shape for every
//!   verb it sends (`/page_open`, `/ctx_pages`, `/collect` …).
//! - [`Lease`] — a window's registration. `/window_register` is the one request the daemon does not
//!   answer and close: the connection *is* the registration, the daemon writes frames down it
//!   (`/focus_page`, `/window_open`) and the window writes reports up it (`/window_pages`). A failed
//!   write or an end-of-file here is the daemon being gone, which is a thing a window must say out loud
//!   rather than half-work around.
//!
//! Nothing in this module opens a store. That is the point of it: [`Lease::register`] and [`call`] are
//! the only ways a window reaches the data, so "a window cannot take the fjall lock" is a property of
//! the code's shape, not of a retry policy.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

/// How long a plain verb may take before the daemon is presumed wedged. A `pages` read over a large
/// store is the slow case and it is still milliseconds; the timeout exists so a half-dead daemon is an
/// error and not a hang.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the registration handshake may take. Shorter than [`CALL_TIMEOUT`] because this one is on
/// the launch path: a window that cannot register has no reason to keep the user waiting.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the daemon listens: a `--socket` beats `daemon { socket … }` beats `$XDG_RUNTIME_DIR/skiffd.sock`.
pub fn socket_path(cfg: &Value, given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(p.to_path_buf());
    }
    if let Some(s) = cfg
        .get("daemon")
        .and_then(|d| d.get("socket"))
        .and_then(Value::as_str)
        && !s.is_empty()
    {
        return Ok(PathBuf::from(s));
    }
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(dir).join("skiffd.sock"));
    }
    Err("XDG_RUNTIME_DIR is not set and no daemon socket is configured".into())
}

/// The one sentence every caller gets when nothing is listening. It names the path (so a wrong
/// `$XDG_RUNTIME_DIR` is visible) and the command that fixes it.
fn nobody_there(socket: &Path, why: &dyn std::fmt::Display) -> String {
    format!(
        "no daemon is listening on {} ({why}) — the store has one writer and it is the daemon; start it with `skiffd run`",
        socket.display()
    )
}

/// One request, one answer, on a connection of its own.
///
/// `Err` is transport, never a verb's refusal: a daemon that answers `{"ok":false,…}` is a success
/// here, because the request was delivered and answered. Only "nobody is there" and "the connection
/// broke" come back as errors.
pub fn call(socket: &Path, request: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| nobody_there(socket, &e))?;
    stream.set_read_timeout(Some(CALL_TIMEOUT)).ok();
    stream.set_write_timeout(Some(CALL_TIMEOUT)).ok();
    write_line(&mut stream, request).map_err(|e| {
        format!(
            "skiffd on {} would not take the request: {e}",
            socket.display()
        )
    })?;
    let line = read_one(&mut stream).map_err(|e| {
        format!(
            "skiffd on {} closed the connection without answering: {e}",
            socket.display()
        )
    })?;
    Ok(line)
}

/// Is a daemon there? A connect is the only answer that cannot lie: a bound socket accepts one whether
/// or not the daemon behind it is still sane, and a stale file refuses it instead of hanging.
pub fn probe(socket: &Path) -> Result<(), String> {
    UnixStream::connect(socket)
        .map(|_| ())
        .map_err(|e| nobody_there(socket, &e))
}

/// A window's lease on the daemon: a connection the daemon keeps.
///
/// One lease per window, because a window is what the daemon routes a click to (one process may hold
/// several windows in swarm mode, and each of them is its own registration).
pub struct Lease {
    socket: PathBuf,
    /// The name the daemon gave this registration (`w1`); frames name it back.
    id: String,
    /// Writes up: reports, goodbyes. Behind a mutex because two strips in one process report at their
    /// own moments and a line must not be interleaved with another.
    up: Mutex<UnixStream>,
    /// Reads down: taken once by [`Lease::watch`], which is the only reader a registration has.
    down: Mutex<Option<UnixStream>>,
    /// Set when the connection ended, for whoever asks after the fact.
    lost: AtomicBool,
    /// Set when this lease is ended **on purpose** ([`Lease::end`]): the EOF that follows is this side's
    /// own doing, not the daemon leaving.
    ///
    /// It matters because the end-of-connection signal used to mean exactly one thing — "the daemon is
    /// gone" — when one process held one window and closing it ended the process anyway. One browser
    /// process now holds a lease per window, and closing a single window ends its lease: read as "the
    /// daemon died", that would take every other window down with it.
    ended: AtomicBool,
}

impl Lease {
    /// Connect and take a registration (`/window_register`). Everything a window needs from the daemon
    /// happens after this; if it fails, there is nothing to fall back on and the caller must say so.
    pub fn register(socket: &Path, pid: u32) -> Result<Self, String> {
        let mut stream = UnixStream::connect(socket).map_err(|e| nobody_there(socket, &e))?;
        stream.set_read_timeout(Some(REGISTER_TIMEOUT)).ok();
        stream.set_write_timeout(Some(REGISTER_TIMEOUT)).ok();
        write_line(
            &mut stream,
            &format!(r#"{{"verb":"/window_register","pid":{pid}}}"#),
        )
        .map_err(|e| format!("skiffd on {}: {e}", socket.display()))?;
        let answer = read_one(&mut stream).map_err(|e| {
            format!(
                "skiffd on {} closed the connection before registering this window: {e}",
                socket.display()
            )
        })?;
        let value: Value = serde_json::from_str(&answer)
            .map_err(|e| format!("skiffd on {}: bad registration answer {answer:?}: {e}", socket.display()))?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(format!(
                "skiffd on {} refused this window: {answer}",
                socket.display()
            ));
        }
        let id = value
            .get("window")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("skiffd on {}: answer names no window: {answer}", socket.display()))?
            .to_string();
        // From here on the read must block until the daemon closes the connection: that EOF is the
        // signal this window reports, so a timeout would turn "the daemon died" into "it was slow".
        stream.set_read_timeout(None).ok();
        let down = stream.try_clone().map_err(|e| e.to_string())?;
        Ok(Self {
            socket: socket.to_path_buf(),
            id,
            up: Mutex::new(stream),
            down: Mutex::new(Some(down)),
            lost: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        })
    }

    /// The daemon's name for this window (`w1`), which is what [`crate::windows::WindowInfo::id`]
    /// reports and what a frame arriving later names.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Send one line up. `Err` means the daemon is gone; the lease is marked so a later
    /// [`Lease::lost`] agrees.
    pub fn send(&self, line: &str) -> Result<(), String> {
        let mut up = self
            .up
            .lock()
            .map_err(|e| format!("lease lock poisoned: {e}"))?;
        write_line(&mut up, line).map_err(|e| {
            self.lost.store(true, Ordering::Relaxed);
            format!("lost the connection to the daemon at {}: {e}", self.socket.display())
        })
    }

    /// Whether the connection this lease rides on has ended.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// End this lease on purpose: say goodbye, and make the connection's end silent.
    ///
    /// Closing one window of a browser process ends one lease, and the reader thread must not read that
    /// as "the daemon is gone" — see [`Lease::ended`]. Best effort on the goodbye: the daemon drops the
    /// registration on EOF anyway, and a window that is closing must not fail because its last line could
    /// not be delivered.
    pub fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        if let Ok(mut up) = self.up.lock() {
            let _ = write_line(&mut up, r#"{"verb":"/window_unregister"}"#);
        }
    }

    /// Start the reader. `on_frame` gets every line the daemon *pushed* (a request, never an answer);
    /// `on_lost` gets the reason the connection ended, once.
    ///
    /// Answers to this window's own reports (`{"ok":true}`) arrive on the same connection and are
    /// dropped here: the window's verbs travel on [`call`], so anything unprompted that is not a request
    /// is bookkeeping.
    pub fn watch<F, L>(self: &Arc<Self>, on_frame: F, on_lost: L)
    where
        F: Fn(&str) + Send + 'static,
        L: Fn(&str) + Send + 'static,
    {
        let Some(stream) = self.down.lock().ok().and_then(|mut slot| slot.take()) else {
            return;
        };
        let socket = self.socket.clone();
        let lease = Arc::clone(self);
        std::thread::spawn(move || {
            let lost = &lease.lost;
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        lost.store(true, Ordering::Relaxed);
                        // This side ended the lease (`Lease::end`): the daemon's goodbye is the answer to
                        // ours, not a daemon that went away. A window closing must not take the rest of
                        // the process's windows with it.
                        if lease.ended.load(Ordering::SeqCst) {
                            return;
                        }
                        on_lost(&format!(
                            "the daemon at {} closed the connection",
                            socket.display()
                        ));
                        return;
                    }
                    Ok(_) => {
                        let line = line.trim_end();
                        if line.is_empty() {
                            continue;
                        }
                        // A frame is a request (it names a verb); the answers to our own reports are not.
                        let is_frame = serde_json::from_str::<Value>(line)
                            .ok()
                            .is_some_and(|v| v.get("verb").is_some());
                        if is_frame {
                            on_frame(line);
                        }
                    }
                    Err(e) => {
                        lost.store(true, Ordering::Relaxed);
                        if lease.ended.load(Ordering::SeqCst) {
                            return;
                        }
                        on_lost(&format!(
                            "lost the connection to the daemon at {}: {e}",
                            socket.display()
                        ));
                        return;
                    }
                }
            }
        });
    }
}

/// One line up, flushed. A registration that was written but sat in a buffer is a registration the
/// daemon never saw.
fn write_line(stream: &mut UnixStream, line: &str) -> std::io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

/// Read exactly one newline-terminated line, a byte at a time.
///
/// Not a `BufReader`: the answer to `/window_register` is followed by frames, and a buffered read would
/// swallow the head of the first one into a buffer that is dropped when this function returns.
fn read_one(stream: &mut UnixStream) -> std::io::Result<String> {
    let mut out: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte)? {
            0 if out.is_empty() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "end of file",
                ));
            }
            0 => break,
            _ if byte[0] == b'\n' => break,
            _ => out.push(byte[0]),
        }
    }
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

/// The daemon as a window sees it: one registration per window (reports up, frames down) and an
/// ordinary [`call`] for every verb the window sends.
///
/// `skiff-window` names what it reports to and what it asks through two traits ([`skiff_window::Registry`]
/// and the dispatcher closure), and neither of them knows whether the other side is in this process or
/// across a socket. This is the far end of that.
#[cfg(feature = "window")]
pub struct SocketRegistry {
    socket: PathBuf,
    /// Every live registration in this process, by the daemon's id. A process may hold several windows
    /// (swarm mode), and each of them is a window the daemon routes to separately.
    leases: Mutex<Vec<Arc<Lease>>>,
}

#[cfg(feature = "window")]
impl SocketRegistry {
    pub fn new(socket: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            socket,
            leases: Mutex::new(Vec::new()),
        })
    }

    fn find(&self, id: &str) -> Option<Arc<Lease>> {
        let leases = self.leases.lock().ok()?;
        leases.iter().find(|l| l.id() == id).cloned()
    }
}

#[cfg(feature = "window")]
impl skiff_window::Registry for SocketRegistry {
    /// Register a window: a connection the daemon keeps, plus the reader that turns what it pushes into
    /// UI tasks.
    ///
    /// A failure here cannot be reported through the return value (the trait answers an id), so it is
    /// said on stderr and ends the window: a window whose rows cannot be written is the old bug wearing
    /// a different hat.
    fn register(&self, pid: u32, sink: skiff_window::Sink) -> String {
        let lease = match Lease::register(&self.socket, pid) {
            Ok(lease) => Arc::new(lease),
            Err(e) => {
                skiff_window::gone(&e);
                return String::new();
            }
        };
        let id = lease.id().to_string();
        // The daemon may already have a frame waiting (a click that landed between the registration and
        // this window's first paint); it is queued on the socket and read here, so nothing is lost.
        lease.watch(
            move |line| {
                let _ = sink(line);
            },
            |why| skiff_window::gone(why),
        );
        if let Ok(mut leases) = self.leases.lock() {
            leases.push(lease);
        }
        id
    }

    fn update(&self, id: &str, pages: Vec<(u64, String)>, console: bool) -> bool {
        let Some(lease) = self.find(id) else {
            return false;
        };
        let rows: Vec<Value> = pages
            .iter()
            .map(|(page_id, target)| serde_json::json!({ "page_id": page_id, "target_id": target }))
            .collect();
        let line = serde_json::json!({
            "verb": "/window_pages",
            "console": console,
            "pages": rows,
        })
        .to_string();
        lease.send(&line).is_ok()
    }

    fn unregister(&self, id: &str) -> bool {
        let Some(lease) = self.find(id) else {
            return false;
        };
        // `end`, not a bare goodbye: the reader thread is watching this same connection, and its EOF must
        // not be reported as the daemon going away — this process has other windows whose leases are
        // still fine, and quitting on the first window that closes is how one closed window would take
        // every other one down.
        lease.end();
        if let Ok(mut leases) = self.leases.lock() {
            leases.retain(|l| l.id() != id);
        }
        true
    }
}
