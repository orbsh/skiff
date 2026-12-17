//! The extension host against a real child process: resident spawn, `initialize`/`hello`
//! handshake, the head-starting event cursor (no history replay), `skiff:before_navigate` verdicts
//! with fail-open policy, and `host:invoke` routed to the same verb dispatcher.
#![cfg(unix)]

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
print(json.dumps({{"type":"hello","name":"probe","schema":{{"on":["mudra:page_open","skiff:before_navigate"]}}}}), flush=True)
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
    elif ev == "mudra:page_open":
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

#[test]
fn a_resident_guest_handshakes_receives_events_answers_navigation_and_invokes_a_verb() {
    let dir = tempfile::tempdir().expect("tempdir");
    let seen = dir.path().join("seen.jsonl");
    let script = write_guest(dir.path(), &seen);
    let config = format!(
        "extensions {{\n    probe {{\n        cmd \"{}\"\n        resident true\n    }}\n}}\n",
        script.display()
    );
    let store = SkiffStore::open(&dir.path().join("store")).expect("store");
    let verbs = Arc::new(Mutex::new(Verbs::new(
        store,
        json!({}),
        dir.path().to_path_buf(),
    )));

    // An event written before the session exists is history: the cursor starts at the log head.
    {
        let mut v = verbs.lock().expect("lock");
        let request =
            json!({"verb": "/page_open", "target_id": "old", "url": "https://before.test"})
                .to_string();
        v.dispatch(&request);
    }

    let host = HostHandle::start(Arc::clone(&verbs), &config, None, None).expect("host");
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
    assert_eq!(frame["event"], json!("mudra:page_open"), "{frame}");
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
