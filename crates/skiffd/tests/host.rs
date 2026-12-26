//! The extension host against a real child process: resident spawn, `initialize`/`hello`
//! handshake, the head-starting event cursor (no history replay), `skiff:before_navigate` verdicts
//! with fail-open policy, and `host:invoke` routed to the same verb dispatcher.
#![cfg(unix)]

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use skiffd::host::{HostHandle, Verdict};
use skiffd::verbs::Verbs;
use skiff_store::SkiffStore;

fn write_guest(dir: &std::path::Path, seen: &std::path::Path) -> std::path::PathBuf {
    let script = dir.join("probe_guest.py");
    let body = format!(
        r#"#!/usr/bin/env python3
import sys, json
seen = {seen:?}
sys.stdin.readline()
print(json.dumps({{"type":"hello","name":"probe","schema":{{"on":["skiff:page_open","skiff:before_navigate","skiff:fill_password"]}}}}), flush=True)
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        v = json.loads(raw)
    except Exception:
        continue
    if v.get("kind") != "call":
        continue
    ev = v.get("event")
    if ev == "skiff:before_navigate":
        url = (v.get("args") or {{}}).get("url", "")
        if "blocked" in url:
            result = {{"verdict": "deny"}}
        elif "redirect-me" in url:
            result = {{"verdict": "redirect", "url": "https://safe.test/"}}
        else:
            result = {{"verdict": "allow"}}
        print(json.dumps({{"id": v.get("id"), "result": result}}), flush=True)
    elif ev == "skiff:fill_password":
        snap = (v.get("args") or {{}}).get("snapshot") or {{}}
        if snap.get("url", "").startswith("https://vault.test"):
            result = {{"ok": True, "user": "me", "password": "s3cret"}}
        else:
            result = {{"ok": False, "err": "no entry"}}
        print(json.dumps({{"id": v.get("id"), "result": result}}), flush=True)
    elif ev == "skiff:page_open":
        with open(seen, "a") as f:
            f.write(raw + "\n")
        print(json.dumps({{"host": {{"type": "invoke", "verb": "/events", "args": {{"tail": 1}}}}}}), flush=True)
        reply = sys.stdin.readline()
        with open(seen + ".reply", "w") as f:
            f.write(reply)
        print(json.dumps({{"id": v.get("id"), "result": {{"done": True}}}}), flush=True)
        break
"#,
        seen = seen.to_string_lossy()
    );
    std::fs::write(&script, body).expect("write guest");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");
    script
}

fn wait_until(mut cond: impl FnMut() -> bool, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

fn set_hook(verbs: &Arc<Mutex<Verbs>>, req: Value) {
    let mut object = req.as_object().expect("hook object").clone();
    object.insert("verb".to_string(), json!("/hook_set"));
    let answer = verbs
        .lock()
        .expect("lock")
        .dispatch(&Value::Object(object).to_string());
    assert!(!answer.contains("\"ok\":false"), "hook_set failed: {answer}");
}

#[test]
fn a_resident_guest_handshakes_receives_events_answers_navigation_and_invokes_a_verb() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = dir.path().join("seen.jsonl");
    let script = write_guest(dir.path(), &seen);
    let store = SkiffStore::open(&dir.path().join("store")).expect("store");
    let verbs = Arc::new(Mutex::new(Verbs::new(
        store,
        json!({}),
        dir.path().to_path_buf(),
    )));
    set_hook(
        &verbs,
        json!({"name": "probe", "cmd": script.display().to_string(), "resident": true, "idle_ttl": 0}),
    );

    // An event written before the session exists is history: the cursor starts at the log head.
    {
        let mut v = verbs.lock().expect("lock");
        let request =
            json!({"verb": "/page_open", "target_id": "old", "url": "https://before.test"})
                .to_string();
        v.dispatch(&request);
    }

    let host = HostHandle::start(Arc::clone(&verbs)).expect("host");
    assert!(
        wait_until(|| host.is_live("probe"), 5),
        "the resident guest never completed its handshake"
    );

    // The intercept plane: deny / allow / redirect; unknown urls fail open as allow.
    assert_eq!(
        host.before_navigate("https://blocked.test/x", "work"),
        (Verdict::Deny, Some("probe".to_string()))
    );
    assert_eq!(
        host.before_navigate("https://ok.test/", ""),
        (Verdict::Allow, None)
    );
    assert_eq!(
        host.before_navigate("https://redirect-me.test/", ""),
        (
            Verdict::Redirect("https://safe.test/".to_string()),
            Some("probe".to_string())
        )
    );

    // The ask face: a declared guest answers with the event row id; ambiguous or undeclared
    // situations fail in the host, not by returning an empty credential.
    let filled = host
        .fill_password(&json!({"url": "https://vault.test/login", "user_hint": "me"}))
        .expect("fill answer");
    assert!(
        filled["event_id"].as_u64().unwrap_or(0) > 0,
        "{filled}"
    );
    assert_eq!(filled["answer"]["ok"], json!(true), "{filled}");
    assert_eq!(filled["answer"]["password"], json!("s3cret"), "{filled}");
    let refused = host
        .fill_password(&json!({"url": "https://other.test/login"}))
        .expect("fill answer");
    assert_eq!(refused["answer"]["ok"], json!(false), "{refused}");
    assert!(
        host.fill_password(&json!({})).unwrap_err().contains("need url"),
        "missing url must be rejected"
    );

    // A new event reaches the session; the guest invokes a verb back through the host.
    {
        let mut v = verbs.lock().expect("lock");
        let request = json!({"verb": "/page_open", "target_id": "new", "url": "https://after.test"})
            .to_string();
        v.dispatch(&request);
    }
    assert!(
        wait_until(
            || {
                std::fs::read_to_string(&seen)
                    .map(|s| s.contains("https://after.test"))
                    .unwrap_or(false)
            },
            5
        ),
        "the guest never received the new page_open event"
    );
    let received = std::fs::read_to_string(&seen).expect("seen");
    assert!(
        !received.contains("https://before.test"),
        "history must not be replayed: {received}"
    );
    let frame: Value = serde_json::from_str(received.lines().next().expect("line")).expect("json");
    assert_eq!(frame["event"], json!("skiff:page_open"), "{frame}");
    assert_eq!(
        frame["args"]["snapshot"]["url"],
        json!("https://after.test"),
        "{frame}"
    );

    let reply_path = dir.path().join("seen.jsonl.reply");
    assert!(
        wait_until(|| reply_path.exists(), 5),
        "the guest never received a host_reply for its invoke"
    );
    let reply = std::fs::read_to_string(&reply_path).expect("reply");
    let reply: Value = serde_json::from_str(reply.trim()).expect("reply json");
    assert!(reply["host_reply"].get("ok").is_some(), "{reply}");
}

#[test]
fn fill_password_cold_starts_a_non_resident_guest() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fill_guest.py");
    let body = r#"#!/usr/bin/env python3
import sys, json
for line in sys.stdin:
    try:
        v = json.loads(line)
    except Exception:
        continue
    if v.get("type") == "initialize":
        print(json.dumps({"type":"hello","name":"fill","schema":{"on":["skiff:fill_password"]}}), flush=True)
    elif v.get("kind") == "call" and v.get("event") == "skiff:fill_password":
        print(json.dumps({"id": v.get("id"), "result": {"ok": True, "password": "cold"}}), flush=True)
"#;
    std::fs::write(&script, body).expect("write guest");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");
    let store = SkiffStore::open(&dir.path().join("store")).expect("store");
    let verbs = Arc::new(Mutex::new(Verbs::new(
        store,
        serde_json::json!({}),
        dir.path().to_path_buf(),
    )));
    set_hook(
        &verbs,
        json!({"name": "fill", "cmd": script.display().to_string(), "resident": false, "idle_ttl": 0}),
    );
    let host = HostHandle::start(Arc::clone(&verbs)).expect("host");
    assert!(!host.is_live("fill"), "nothing should be spawned before the ask");
    let filled = host
        .fill_password(&json!({"url": "https://example.org/login"}))
        .expect("fill answer");
    assert_eq!(filled["answer"]["password"], json!("cold"), "{filled}");
}

#[test]
fn http_carrier_posts_declared_events_to_a_loopback_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut raw = Vec::new();
            let _ = stream.read_to_end(&mut raw);
            let text = String::from_utf8_lossy(&raw).to_string();
            if let Some((_, body)) = text.split_once("\r\n\r\n") {
                sink.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(body.to_string());
            }
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SkiffStore::open(&dir.path().join("store")).expect("store");
    let verbs = Arc::new(Mutex::new(Verbs::new(
        store,
        json!({}),
        dir.path().to_path_buf(),
    )));
    set_hook(
        &verbs,
        json!({"name": "hooky", "url": format!("http://{addr}/hook"), "on": "skiff:page_open"}),
    );
    let host = HostHandle::start(Arc::clone(&verbs)).expect("host");
    {
        let mut v = verbs.lock().expect("lock");
        let request =
            json!({"verb": "/page_open", "target_id": "t1", "url": "https://http.test/a"})
                .to_string();
        v.dispatch(&request);
    }
    assert!(
        wait_until(
            || {
                !received
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty()
            },
            5
        ),
        "the HTTP endpoint never received the page_open event"
    );
    let body = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)[0]
        .clone();
    let value: Value = serde_json::from_str(body.trim()).expect("json body");
    assert_eq!(value["event"], json!("skiff:page_open"), "{value}");
    assert!(value["event_id"].as_u64().unwrap_or(0) > 0, "{value}");
    assert_eq!(value["args"]["url"], json!("https://http.test/a"), "{value}");
    drop(host);
}

#[test]
fn a_guest_emits_an_event_into_the_log() {
    // Contract: `ctx.emit(event, data)` from a guest appends one event row (kind = event name,
    // args = data JSON) that any subscriber reads back through `/events`; the arm carries no
    // reply, so the guest sends it and carries on.
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("emitter_guest.py");
    let body = r#"#!/usr/bin/env python3
import sys, json
sys.stdin.readline()
print(json.dumps({"type":"hello","name":"emitter","schema":{"on":["skiff:never"]}}), flush=True)
print(json.dumps({"host":{"type":"emit","args":{"event":"probe:report","data":{"n":7,"text":"hi"}}}}), flush=True)
print(json.dumps({"host":{"type":"emit","args":{"event":"probe:bytes","data":{"$acc":"aGk="}}}}), flush=True)
for raw in sys.stdin:
    pass
"#;
    std::fs::write(&script, body).expect("write guest");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");
    let store = SkiffStore::open(&dir.path().join("store")).expect("store");
    let verbs = Arc::new(Mutex::new(Verbs::new(
        store,
        json!({}),
        dir.path().to_path_buf(),
    )));
    set_hook(
        &verbs,
        json!({"name": "emitter", "cmd": script.display().to_string(), "resident": true, "idle_ttl": 0}),
    );
    let host = HostHandle::start(Arc::clone(&verbs)).expect("host");
    assert!(
        wait_until(|| host.is_live("emitter"), 5),
        "the emitter guest never completed its handshake"
    );
    let emitted = Arc::new(Mutex::new(Value::Null));
    let slot = Arc::clone(&emitted);
    assert!(
        wait_until(
            || {
                let answer = verbs
                    .lock()
                    .expect("lock")
                    .dispatch(r#"{"verb":"/events","cursor":0,"limit":100}"#);
                let value: Value = serde_json::from_str(&answer).expect("json");
                if let Some(row) = value["events"]
                    .as_array()
                    .and_then(|rows| rows.iter().find(|r| r["kind"] == json!("probe:report")))
                {
                    *slot.lock().expect("slot") = row.clone();
                    return true;
                }
                false
            },
            5
        ),
        "the guest's emit never reached the event log"
    );
    let row = emitted.lock().expect("slot").clone();
    assert_eq!(row["args"]["n"], json!(7), "{row}");
    assert_eq!(row["args"]["text"], json!("hi"), "{row}");

    // The byte cell's JSON spelling: the snapshot holds acc's `$acc` mapping, not the retired
    // `$cbor` spelling; the event row is the value as the carrier handed it over.
    let mut bytes_checked = false;
    for _ in 0..100 {
        let answer = verbs
            .lock()
            .expect("lock")
            .dispatch(r#"{"verb":"/events","cursor":0,"limit":100}"#);
        let value: Value = serde_json::from_str(&answer).expect("json");
        if let Some(row) = value["events"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["kind"] == json!("probe:bytes")))
        {
            assert_eq!(row["args"], json!({"$acc": "aGk="}), "{row}");
            assert!(row["args"].get("$cbor").is_none(), "{row}");
            bytes_checked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(bytes_checked, "the byte-shaped emit never reached the event log");
    drop(host);
}
