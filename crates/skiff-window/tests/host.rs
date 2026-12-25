//! A second window is a **verb to the running browser process**, not a second CEF boot.
//!
//! This is the property the whole arrangement rests on. Two browser processes cannot share a profile —
//! chromium's `ProcessSingleton` makes the second one forward its request and exit, with no window and no
//! error a user could read — so two windows that share cookies have to be two windows of one process. The
//! way that stays true is structural: the only way to get a window is `/window_open` on the control socket,
//! and a caller that finds a process answering never starts one.
//!
//! None of that needs CEF to check. The browser process's half is a handler over a socket, and these tests
//! stand in for CEF with a counter: what is under test is the protocol, the decision, and the refusals.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use skiff_window::host;

/// A socket path in a directory of its own, next to the daemon socket it belongs with.
fn a_control_socket() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = host::socket_path(&dir.path().join("skiffd.sock"));
    (dir, socket)
}

/// A stand-in for the browser process: counts the windows it is asked for, and answers like the real one.
fn counting_host(opened: Arc<AtomicUsize>) -> host::Handler {
    Arc::new(move |request: &Value| match request.get("verb").and_then(Value::as_str) {
        Some("/window_open") => {
            let count = opened.fetch_add(1, Ordering::SeqCst) + 1;
            json!({ "ok": true, "url": request["url"], "windows": count })
        }
        Some("/host_status") => json!({
            "ok": true,
            "pid": std::process::id(),
            "windows": opened.load(Ordering::SeqCst),
        }),
        other => json!({ "ok": false, "err": format!("no verb {other:?}") }),
    })
}

#[test]
fn the_socket_is_the_daemons_sibling() {
    let path = host::socket_path(Path::new("/run/user/1000/skiffd.sock"));
    assert_eq!(path, Path::new("/run/user/1000/skiffd-window.sock"));
    // Same directory, so one `$XDG_RUNTIME_DIR` finds both; different name, because they are two processes.
    assert_ne!(path, Path::new("/run/user/1000/skiffd.sock"));
}

#[test]
fn a_second_window_is_a_request_to_the_process_that_is_already_running() {
    let (_dir, socket) = a_control_socket();
    let opened = Arc::new(AtomicUsize::new(0));
    let server = host::bind(&socket, counting_host(Arc::clone(&opened))).expect("bind");
    assert!(host::alive(&socket), "a bound control socket answers");

    // `start` is the caller's half — spawn the browser process — and the property under test is that it is
    // never reached while a process answers: a window is a verb, not a boot.
    let first = host::ensure_window(&socket, "https://example.org/a", |_| {
        panic!("a browser process is already serving: no second CEF boot")
    })
    .expect("first window");
    assert_eq!(first["windows"], json!(1), "{first}");

    let second = host::ensure_window(&socket, "https://example.org/b", |_| {
        panic!("the second window must not start a process either")
    })
    .expect("second window");
    assert_eq!(second["windows"], json!(2), "{second}");
    assert_eq!(second["url"], json!("https://example.org/b"));

    // Two requests, one server: the same socket answered both, which is the whole of "one process, many
    // windows" at this layer.
    assert_eq!(opened.load(Ordering::SeqCst), 2);
    let status = host::request(&socket, &json!({ "verb": "/host_status" })).expect("status");
    assert_eq!(status["ok"], json!(true), "{status}");
    assert_eq!(server.path(), socket.as_path());
}

#[test]
fn with_nothing_answering_a_window_starts_the_process_first() {
    let (_dir, socket) = a_control_socket();
    assert!(!host::alive(&socket), "nothing is listening yet");

    let opened = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(AtomicUsize::new(0));
    let answer = {
        let opened = Arc::clone(&opened);
        let started = Arc::clone(&started);
        host::ensure_window(&socket, "https://example.org/first", move |path| {
            started.fetch_add(1, Ordering::SeqCst);
            // The started process's half: bind the socket the caller is about to ask on.
            host::bind(path, counting_host(opened)).map(|_| ())
        })
    }
    .expect("the window the started process served");
    assert_eq!(started.load(Ordering::SeqCst), 1, "no process was started");
    assert_eq!(answer["windows"], json!(1), "{answer}");
}

#[test]
fn a_refusal_is_an_error_with_the_browser_process_own_words() {
    let (_dir, socket) = a_control_socket();
    let handler: host::Handler = Arc::new(|_| {
        json!({ "ok": false, "err": "CEF made no window for \"about:blank\"" })
    });
    host::bind(&socket, handler).expect("bind");

    let err = host::ensure_window(&socket, "about:blank", |_| Ok(()))
        .expect_err("a refusal must not read as a window");
    assert!(err.contains("refused the window"), "{err}");
    assert!(err.contains("CEF made no window"), "its own words: {err}");
}

#[test]
fn the_socket_takes_one_browser_process_and_says_whose_it_is() {
    let (_dir, socket) = a_control_socket();
    let first = host::bind(&socket, counting_host(Arc::new(AtomicUsize::new(0)))).expect("first");
    // A second process would be refused by chromium's ProcessSingleton later, with nothing readable; here it
    // is refused by name, and — the part that matters — the first process's socket is left alone.
    let err = match host::bind(&socket, counting_host(Arc::new(AtomicUsize::new(0)))) {
        Ok(_) => panic!("two browser processes on one socket"),
        Err(e) => e,
    };
    assert!(err.contains("another browser process"), "{err}");
    assert!(err.contains(&socket.display().to_string()), "{err}");
    assert!(host::alive(&socket), "the first process is still serving");
    assert_eq!(first.path(), socket.as_path());
    let answer = host::request(&socket, &json!({ "verb": "/host_status" })).expect("still serving");
    assert_eq!(answer["ok"], json!(true), "{answer}");
}

#[test]
fn a_socket_nobody_answers_is_stale_and_does_not_block_a_start() {
    let (_dir, socket) = a_control_socket();
    // The process died without cleaning up: the file is there, the listener is not.
    std::fs::write(&socket, b"").expect("a leftover file");
    assert!(!host::alive(&socket));
    host::bind(&socket, counting_host(Arc::new(AtomicUsize::new(0))))
        .expect("a stale socket is removed, not a reason to refuse");
    assert!(host::alive(&socket));
    let answer = host::request(&socket, &json!({ "verb": "/host_status" })).expect("serving");
    assert_eq!(answer["ok"], json!(true), "{answer}");
}
