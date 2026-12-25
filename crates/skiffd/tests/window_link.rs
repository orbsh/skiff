//! A window is a **client** of the daemon: it opens no store, it links to one over the socket.
//!
//! This is the property that used to be false and cost a user their index. Every process that opened
//! `~/.local/share/skiff/store` took fjall's lock file, so a second one died with `FjallError: Locked` —
//! and an orphan window that had lost its window kept the lock while every new launch died silently. The
//! fix is structural, not a retry: the daemon is the only writer, and a window reaches the store through
//! the daemon's socket or not at all.
//!
//! What can be tested without CEF is exactly the part that was wrong:
//!
//! - with nothing listening, the window's link fails **loudly** and creates no store;
//! - against a socket, [`skiffd::client::Lease`] registers, reports up, receives frames down, and notices
//!   the daemon leaving;
//! - against a real `skiffd run`, two windows register at once and both are listed — the protocol half of
//!   "two windows, one store".
//!
//! What these tests cannot cover is CEF raising an OS window; that is a hand check, and the arrangement it
//! depends on (`main::window` never calls `open_store`) is visible in one grep.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use skiffd::client::{self, Lease};

/// A socket path under a directory of our own that nothing is serving.
fn a_socket_nobody_serves() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("skiffd.sock");
    (dir, socket)
}

/// The one sentence every caller gets. It names the path and the command that fixes it: "nothing happens
/// when I press Mod+grave" has to be able to become "oh, the daemon is not up".
fn says_nobody_is_there(err: &str, socket: &Path) -> bool {
    err.contains("no daemon is listening on")
        && err.contains(&socket.display().to_string())
        && err.contains("skiffd run")
}

#[test]
fn a_window_with_no_daemon_says_so_and_opens_no_store() {
    let (_dir, socket) = a_socket_nobody_serves();

    // The probe a window runs before CEF boots. It must fail, and the message must be actionable.
    let err = client::probe(&socket).expect_err("nothing is listening");
    assert!(says_nobody_is_there(&err, &socket), "{err}");

    // And the registration itself — the thing that used to be `open_store()` — cannot succeed either.
    let err = match Lease::register(&socket, std::process::id()) {
        Ok(_) => panic!("nothing is listening, so a lease cannot be taken"),
        Err(e) => e,
    };
    assert!(says_nobody_is_there(&err, &socket), "{err}");
}

#[test]
fn the_cli_path_fails_loudly_and_leaves_no_store_behind() {
    // The same failure through the real binary, with its own environment: no daemon, an empty data
    // directory, and a check that the run did not quietly create a store it had no business opening.
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dir.path().join("home");
    let runtime = dir.path().join("run");
    std::fs::create_dir_all(&runtime).expect("runtime dir");
    let local = dir.path().join("local");
    std::fs::create_dir_all(&local).expect("localappdata dir");
    let out = Command::new(env!("CARGO_BIN_EXE_skiffd"))
        .arg("call")
        .arg(r#"{"verb":"status"}"#)
        .env("SKIFF_HOME", &home)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("LOCALAPPDATA", &local)
        .output()
        .expect("run skiffd call");
    assert!(!out.status.success(), "a call with no daemon is a failure");
    let stderr = String::from_utf8_lossy(&out.stderr);
    // Each platform's `skiff_ipc::default_endpoint("skiffd.sock")` spelling, so the test exercises
    // the default path on whichever OS runs it.
    #[cfg(unix)]
    let expected = runtime.join("skiffd.sock");
    #[cfg(windows)]
    let expected = local.join("skiff").join("run").join("skiffd.sock");
    assert!(
        says_nobody_is_there(&stderr, &expected),
        "{stderr}"
    );
    assert!(
        !home.join("store").exists(),
        "a process that only talks to the daemon created {}",
        home.join("store").display()
    );
}

/// A socket that behaves like the daemon's registration half, with no store and no CEF: enough to prove
/// what a window does with the connection once it has one.
struct Stub {
    socket: PathBuf,
    _dir: tempfile::TempDir,
}

impl Stub {
    fn start() -> Self {
        let (dir, socket) = a_socket_nobody_serves();
        let listener = skiff_ipc::Listener::bind(&socket).expect("bind stub");
        std::thread::spawn(move || {
            let Ok(mut stream) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            // The handshake: the window announces itself and the stub names it.
            let mut got = String::new();
            if reader.read_line(&mut got).unwrap_or(0) == 0 {
                return;
            }
            let request: Value = serde_json::from_str(got.trim_end()).unwrap_or(Value::Null);
            assert_eq!(
                request.get("verb").and_then(Value::as_str),
                Some("/window_register"),
                "a window's first line is its registration"
            );
            assert_eq!(request.get("pid").and_then(Value::as_u64), Some(99));
            writeln!(stream, r#"{{"ok":true,"window":"w1"}}"#).ok();
            // One report, answered the way the daemon answers reports (that answer must not surface as a
            // frame).
            got.clear();
            if reader.read_line(&mut got).unwrap_or(0) == 0 {
                return;
            }
            let report: Value = serde_json::from_str(got.trim_end()).unwrap_or(Value::Null);
            assert_eq!(
                report.get("verb").and_then(Value::as_str),
                Some("/window_pages"),
                "a window reports what it holds up the same connection"
            );
            writeln!(stream, r#"{{"ok":true}}"#).ok();
            // A frame the daemon pushes, and one answer-shaped line in front of it.
            writeln!(stream, r#"{{"ok":true}}"#).ok();
            writeln!(
                stream,
                r#"{{"verb":"/focus_page","page_id":7,"target_id":"w2"}}"#
            )
            .ok();
            // Then the daemon dies: EOF is the only "gone" a socket reports.
            drop(stream);
        });
        Self { socket, _dir: dir }
    }
}

#[test]
fn a_window_registers_over_the_socket_and_hears_the_daemon_leave() {
    let stub = Stub::start();
    let lease = Arc::new(Lease::register(&stub.socket, 99).expect("register"));
    assert_eq!(lease.id(), "w1", "the daemon names the window");

    let (frames, from_stub) = mpsc::channel::<String>();
    let (lost, gone) = mpsc::channel::<String>();
    lease.watch(
        move |line| {
            let _ = frames.send(line.to_string());
        },
        move |why| {
            let _ = lost.send(why.to_string());
        },
    );

    // What the window holds, reported up the same connection the frames come down.
    lease
        .send(r#"{"verb":"/window_pages","console":true,"pages":[]}"#)
        .expect("report");

    // The pushed frame arrives; the answer-shaped line in front of it does not (a window's verbs travel
    // on their own connection, so an unprompted `{"ok":true}` is bookkeeping, not a request).
    let frame = from_stub
        .recv_timeout(Duration::from_secs(10))
        .expect("a frame");
    assert!(frame.contains("/focus_page"), "{frame}");
    assert!(
        from_stub.recv_timeout(Duration::from_millis(200)).is_err(),
        "an answer was delivered as a frame"
    );

    // And when the far end goes away, the window is told: no crash, no silent hang.
    let why = gone.recv_timeout(Duration::from_secs(10)).expect("a goodbye");
    assert!(why.contains("closed the connection"), "{why}");
    assert!(lease.lost(), "the lease knows it is gone");
}

/// A daemon on a socket and a data directory nobody else has, with a *copy* of nothing: `SKIFF_HOME`
/// points into the tempdir, so the user's real store is never opened by a test.
struct Daemon {
    child: Child,
    socket: PathBuf,
    _dir: tempfile::TempDir,
}

impl Daemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket = dir.path().join("skiffd.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_skiffd"))
            .arg("run")
            .arg("--socket")
            .arg(&socket)
            .env("SKIFF_HOME", dir.path().join("home"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn skiffd run");
        let daemon = Self {
            child,
            socket,
            _dir: dir,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if skiff_ipc::Stream::connect(&daemon.socket).is_ok() {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("skiffd never bound {}", daemon.socket.display());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn two_windows_link_to_one_daemon_at_once() {
    let daemon = Daemon::start();
    // Two windows, two leases, one store: each process opens nothing, so there is no lock to lose and
    // nothing to serialise on this side.
    let first = Arc::new(Lease::register(&daemon.socket, 11).expect("first window"));
    let second = Arc::new(Lease::register(&daemon.socket, 22).expect("second window"));
    assert_ne!(first.id(), second.id(), "each registration gets its own name");

    let listed = client::call(&daemon.socket, r#"{"verb":"/windows"}"#).expect("call");
    let listed: Value = serde_json::from_str(&listed).expect("json");
    let rows = listed["windows"].as_array().expect("windows");
    assert_eq!(rows.len(), 2, "{listed}");

    // The window's other channel: a verb through `call` answers from the same daemon and the same store.
    let status = client::call(&daemon.socket, r#"{"verb":"status"}"#).expect("call");
    let status: Value = serde_json::from_str(&status).expect("json");
    assert_eq!(status.get("ok"), Some(&json!(true)), "{status}");
    assert_eq!(status["open_pages"], json!(0), "{status}");
}

/// One browser process holds a lease per window, so closing one window ends one connection. That end must
/// not read as "the daemon is gone": the process still has other windows, and a lease EOF that quit the
/// whole message loop would close them all — the exact "closing one window kills the others" bug this test
/// exists to keep dead.
#[test]
fn ending_one_window_lease_is_not_the_daemon_leaving() {
    let daemon = Daemon::start();
    let closing = Arc::new(Lease::register(&daemon.socket, 11).expect("the closing window"));
    let staying = Arc::new(Lease::register(&daemon.socket, 11).expect("the window that stays"));

    let (lost, gone) = mpsc::channel::<String>();
    closing.watch(
        |_| {},
        move |why| {
            let _ = lost.send(why.to_string());
        },
    );
    let (frames, seen) = mpsc::channel::<String>();
    staying.watch(
        move |line| {
            let _ = frames.send(line.to_string());
        },
        |_| {},
    );

    // The window closes: goodbye, and the daemon drops that registration.
    closing.end();
    assert!(
        gone.recv_timeout(Duration::from_millis(500)).is_err(),
        "a window closing was reported as the daemon going away"
    );

    // The other window is still a registration the daemon can route to — that is what "the others keep
    // working" means on this side of the socket.
    let listed = client::call(&daemon.socket, r#"{"verb":"/windows"}"#).expect("call");
    let listed: Value = serde_json::from_str(&listed).expect("json");
    let rows = listed["windows"].as_array().expect("windows");
    assert_eq!(rows.len(), 1, "{listed}");
    assert_eq!(rows[0]["id"], json!(staying.id()), "{listed}");
    assert!(!staying.lost(), "the surviving lease is still live");
    assert!(seen.try_recv().is_err(), "no frame was due yet");
}
