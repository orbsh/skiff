//! The browser process's control plane: one process, one profile, many windows.
//!
//! A window used to *be* a process. `skiffd window <url>` booted CEF, took a profile of its own
//! (`cef-cache/w<pid>`), showed one page and exited when it closed — which is not the model CEF has
//! (every window of one browser process), and chromium enforced the difference: a second process
//! sharing `root_cache_path` is told `Opening in existing browser session.` and exits with no window and
//! nothing the user can read. Two windows therefore kept two cookie jars, and no window could ever see
//! another one's login.
//!
//! So opening a window is a **verb**, not a process: `skiffd window <url>` asks the browser process that
//! is already running (`/window_open` on this socket), and starts one only when nothing answers. The
//! answer is written once CEF has made the OS window, so "the command returned" and "the window exists"
//! are the same fact — and a browser process that will not open it says why, in words, instead of
//! leaving a blank screen. The same socket answers `/host_status` (`pid`, how many windows), which is
//! what a caller polls while a freshly started process comes up.
//!
//! The socket lives beside the daemon's (`$XDG_RUNTIME_DIR/skiffd-window.sock`) because they are two
//! faces of one session: the daemon owns the store, the browser process owns the windows, and neither
//! can be found by guessing a pid. Nothing here opens a store — a browser process reaches the data
//! through `skiffd`, exactly as a window process did.
//!
//! This crate cannot depend on `skiffd` (the dependency runs the other way), so the one-line framing is
//! spelled again here rather than shared with `skiffd::client`: request JSON in, answer JSON out, one
//! line each way, and end-of-file on a request that never gets an answer.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

/// The browser process's socket: the daemon's own name with a prefix, in the same directory.
pub const SOCKET_NAME: &str = "skiffd-window.sock";

/// How long a control request may take before the browser process is presumed wedged. Opening a window
/// is a few hundred milliseconds of CEF work; the timeout exists so a half-dead process is an error and
/// not a launcher that hangs.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What one request asks of the process: `value` in, answer out, on whatever thread serves it.
pub type Handler = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

/// Where the browser process listens, given where the daemon does.
pub fn socket_path(daemon_socket: &Path) -> PathBuf {
    daemon_socket.with_file_name(SOCKET_NAME)
}

/// Is a browser process answering on this socket?
///
/// A connect is the only answer that cannot lie: a bound socket accepts one whether or not the process
/// behind it is still sane, and a stale file refuses it instead of hanging.
pub fn alive(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// One request, one answer, on a connection of its own.
///
/// `Err` is transport — nobody listening, or a connection that ended without an answer. A verb's
/// refusal is an `Ok` carrying `{"ok":false,…}`: it was delivered and it was answered, which is what
/// [`ensure_window`] turns into a sentence for the user.
pub fn request(socket: &Path, request: &Value) -> Result<Value, String> {
    request_with_timeout(socket, request, REQUEST_TIMEOUT)
}

/// The same round trip with a caller-chosen wait: an OSR capture has its own 15 s watchdog and is
/// allowed to take longer than opening a window.
pub fn request_with_timeout(socket: &Path, request: &Value, timeout: Duration) -> Result<Value, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| {
        format!(
            "no browser process is listening on {} ({e})",
            socket.display()
        )
    })?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    write_line(&mut stream, &request.to_string()).map_err(|e| {
        format!(
            "the browser process on {} would not take the request: {e}",
            socket.display()
        )
    })?;
    let line = read_one(&mut stream).map_err(|e| {
        format!(
            "the browser process on {} closed the connection without answering: {e}",
            socket.display()
        )
    })?;
    serde_json::from_str(&line)
        .map_err(|e| format!("the browser process on {} answered {line:?}, which is not JSON: {e}", socket.display()))
}

/// A window on `url`, in the process that is already running — starting one only when nothing answers.
///
/// `start` is the caller's half (spawn the binary, wait for this socket), passed in because starting a
/// process is the one part of this that is not a socket: it knows about `current_exe`, the data
/// directory and the log file, and none of that belongs in the window layer. What matters here is the
/// shape — **if a browser process answers, nothing is started** — which is why a test can hand in a
/// `start` that refuses to be called at all.
///
/// A refusal by the browser process is an error with its own words in it: "the command returned" must
/// never be mistaken for "there is a window".
pub fn ensure_window<F>(socket: &Path, url: &str, start: F) -> Result<Value, String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    if !alive(socket) {
        start(socket)?;
    }
    // External opens join the current window as a tab; cold start has no strip, so the browser
    // process makes the first window. `Alt+s`/`Alt+o` still call `/window_open` without `tab`.
    let answer = request(socket, &json!({ "verb": "/window_open", "url": url, "tab": true }))?;
    if answer.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(answer)
    } else {
        Err(refusal(&answer))
    }
}

/// A window showing what the last session had open — or the index page, when this call finds a browser
/// process already running.
///
/// `skiffd window` with no address means "the browser as I left it". Two cases, and they are different
/// facts:
///
/// - **nothing is serving**, so this call starts the process, and the process's first window is the one
///   that restores: a cold start has a session behind it to come back to;
/// - **a process is already serving**, so nothing is being restored — its windows are open right now,
///   and a second window full of the pages you are looking at would be a duplicate. That window is the
///   index page, which is what a browser with no address to go to shows.
pub fn ensure_restored<F>(socket: &Path, start: F) -> Result<Value, String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let cold = !alive(socket);
    if cold {
        start(socket)?;
    }
    let ask = if cold {
        json!({ "verb": "/window_open", "restore": true })
    } else {
        json!({ "verb": "/window_open", "url": crate::app::CONSOLE })
    };
    let answer = request(socket, &ask)?;
    if answer.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(answer)
    } else {
        Err(refusal(&answer))
    }
}

/// The browser process's refusal, as a sentence, keeping its own words.
fn refusal(answer: &Value) -> String {
    let why = answer
        .get("err")
        .and_then(Value::as_str)
        .unwrap_or("no reason given");
    format!("the browser process refused the window: {why}")
}

/// A listening browser process.
///
/// It owns nothing the caller must keep: the listener thread holds the socket, and the process's exit
/// is what closes it. The handle exists so `start` can say "this process is serving now" without
/// leaving a detached thread unaccounted for.
pub struct Server {
    path: PathBuf,
}

impl Server {
    /// Where this server listens — the caller prints it, so a wrong `$XDG_RUNTIME_DIR` is visible.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Bind the control socket and answer requests on it, on threads of our own.
///
/// One socket, one browser process: a second process that finds this one alive is refused here, by
/// name, instead of by chromium's `ProcessSingleton` half a second later (`Opening in existing browser
/// session.`, `cef_initialize returned 0`, no window and no error the user could read). The caller is
/// expected to hold the one-process lock before calling; this check is what makes the socket itself
/// safe when two processes race to start.
///
/// A socket file nobody answers is stale — a process that died without cleaning up — and is removed, so
/// a crash does not need a manual `rm` before the next launch.
pub fn bind(path: &Path, handle: Handler) -> Result<Server, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let listener = match UnixListener::bind(path) {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if alive(path) {
                return Err(format!(
                    "another browser process is already serving {}: one process, one profile, many windows",
                    path.display()
                ));
            }
            std::fs::remove_file(path)
                .map_err(|e| format!("stale socket {}: {e}", path.display()))?;
            UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?
        }
        Err(e) => return Err(format!("bind {}: {e}", path.display())),
    };
    crate::trace(&format!("control socket on {}", path.display()));
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let handle = Arc::clone(&handle);
            // One thread per connection: a window request waits for CEF's UI thread, and a `/host_status`
            // probe behind it must not wait for that window.
            std::thread::spawn(move || {
                let _ = answer_one(&mut stream, &handle);
            });
        }
    });
    Ok(Server {
        path: path.to_path_buf(),
    })
}

/// One connection: a request line in, an answer line out.
fn answer_one(stream: &mut UnixStream, handle: &Handler) -> Result<(), String> {
    // A client that connects and never writes must not hold a thread for ever.
    stream.set_read_timeout(Some(REQUEST_TIMEOUT)).ok();
    stream.set_write_timeout(Some(REQUEST_TIMEOUT)).ok();
    let line = read_one(stream).map_err(|e| format!("no request: {e}"))?;
    let request: Value =
        serde_json::from_str(&line).map_err(|e| format!("{line:?} is not a request: {e}"))?;
    let answer = handle(&request);
    crate::trace(&format!("control {line} → {answer}"));
    write_line(stream, &answer.to_string()).map_err(|e| format!("answer: {e}"))
}

// ================= the CEF half =================

/// Where this process was told to listen. Set before `initialize`, read when the context exists — the
/// same hand-over as `attach_registry`, and for the same reason: the listener may only start once CEF
/// can make a window, which is `on_context_initialized`.
static CONTROL: OnceLock<PathBuf> = OnceLock::new();

/// Tell the browser process where its control socket goes. Called once, before `initialize`.
pub fn listen_at(path: &Path) {
    let _ = CONTROL.set(path.to_path_buf());
}

/// The socket this process was told to listen on, if it was.
pub fn control_path() -> Option<&'static Path> {
    CONTROL.get().map(PathBuf::as_path)
}

/// Start serving, if this process was given a socket to serve. `false` means "not a browser process":
/// a collector, a batch, or the `cef` probe, which have no windows to open on request.
///
/// Called from `on_context_initialized` — after CEF initialized, which is the first moment a request may
/// create a browser.
pub fn start() -> bool {
    let Some(path) = control_path() else {
        return false;
    };
    let handle: Handler = Arc::new(|request: &Value| answer(request));
    match bind(path, handle) {
        Ok(server) => {
            println!("skiffd browser: windows on request ({})", server.path().display());
            true
        }
        // A second browser process is refused by the lock before it gets here; if it somehow did, this
        // is a sentence on stderr rather than a process that looks alive and opens nothing.
        Err(e) => {
            eprintln!("skiffd: {e}");
            false
        }
    }
}

/// The verbs a browser process answers for itself.
///
/// Three, and all three are about windows: everything else a caller wants is the daemon's (`status`,
/// `pages`, …), asked on the daemon's socket. Keeping the browser's verbs this small is what stops a
/// second verb table from growing here.
fn answer(request: &Value) -> Value {
    match request.get("verb").and_then(Value::as_str).unwrap_or("") {
        // A window with no address is the process's own answer: the last session, or the index page. It
        // is the one request that has to consult the daemon, which is why it is a verb of its own rather
        // than a url the caller made up.
        "/window_open"
            if request.get("restore").and_then(Value::as_bool) == Some(true) =>
        {
            crate::app::restore_on_ui()
        }
        "/window_open" => {
            let url = request
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .unwrap_or("about:blank");
            let page_id = request.get("page_id").and_then(Value::as_u64);
            let tab = request.get("tab").and_then(Value::as_bool).unwrap_or(false);
            crate::app::open_on_ui(url, page_id, tab)
        }
        // Off-screen capture inside the one browser process: the hidden windowless browser shares
        // this process's profile and RequestContext, so cookies/logins from the windows apply. A
        // separate `skiffd collect` process cannot share the profile (ProcessSingleton).
        "/osr_capture" => {
            let Some(url) = request.get("url").and_then(Value::as_str) else {
                return json!({ "ok": false, "err": "url required" });
            };
            let Some(out) = request.get("out").and_then(Value::as_str) else {
                return json!({ "ok": false, "err": "out required" });
            };
            let scripts = request.get("scripts").and_then(Value::as_bool).unwrap_or(false);
            match crate::collect::embedded(url, Path::new(out), scripts) {
                Ok(line) => serde_json::from_str(&line)
                    .unwrap_or_else(|err| json!({ "ok": false, "err": format!("collector answered {line:?}: {err}") })),
                Err(why) => json!({ "ok": false, "err": why }),
            }
        }
        // Markdown export batch inside the one browser process: hidden browsers share the windows'
        // profile/session and the daemon's verb channel, exactly like a visible tab's `m` export.
        "/osr_batch" => {
            let urls: Vec<String> = request
                .get("urls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if urls.is_empty() {
                return json!({ "ok": false, "err": "urls required" });
            }
            match crate::batch::embedded(urls) {
                Ok(line) => serde_json::from_str(&line)
                    .unwrap_or_else(|err| json!({ "ok": false, "err": format!("batch answered {line:?}: {err}") })),
                Err(why) => json!({ "ok": false, "err": why }),
            }
        }
        // What "is a browser process running" means, and the pid `ps` should show: one process, however
        // many windows it is showing.
        "/host_status" => json!({
            "ok": true,
            "pid": std::process::id(),
            "windows": crate::app::live_windows(),
            "socket": control_path().map(|p| p.display().to_string()).unwrap_or_default(),
        }),
        // What those windows are showing — the strip, which only the UI thread knows. A window count
        // cannot tell a closed tab from a closed window, and that difference is the whole of `z`.
        "/host_tabs" => crate::app::tabs_on_ui(),
        other => json!({ "ok": false, "err": format!("the browser process has no verb {other:?}") }),
    }
}

// ================= framing =================

/// One line up, flushed. A request written but left in a buffer is a request nobody received.
fn write_line(stream: &mut UnixStream, line: &str) -> std::io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

/// Read exactly one newline-terminated line.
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
