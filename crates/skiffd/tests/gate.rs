//! `/before_navigate` end to end: CEF would call it from `OnBeforeBrowse`, but the protocol is the
//! same one line on the socket or a POST to the loopback HTTP listener. Both carriers answer from the
//! extension host (200 ms budget, fail-open) and the guest's own `host:invoke` during the verdict
//! proves the daemon is not holding the dispatcher lock while it waits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Daemon {
    child: Child,
    dir: tempfile::TempDir,
    socket: PathBuf,
    port: u16,
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind 0");
    listener.local_addr().expect("addr").port()
}

fn write_guest(dir: &Path) -> PathBuf {
    let script = dir.join("gate_guest.py");
    let body = r#"#!/usr/bin/env python3
import sys, json
sys.stdin.readline()
print(json.dumps({"type":"hello","name":"probe","schema":{"on":["skiff:before_navigate"]}}), flush=True)
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        v = json.loads(raw)
    except Exception:
        continue
    if v.get("kind") != "call" or v.get("event") != "skiff:before_navigate":
        continue
    # Prove the daemon's dispatcher lock is free while the gate waits: invoke a verb from inside the
    # verdict. If the gate held the Verbs mutex this would deadlock until the budget expired.
    print(json.dumps({"host": {"type": "invoke", "verb": "/events", "args": {"tail": 0}}}), flush=True)
    reply = sys.stdin.readline()
    if '"ok"' not in reply and '"error"' not in reply:
        print(json.dumps({"id": v.get("id"), "result": {"verdict": "deny"}}), flush=True)
        continue
    url = (v.get("args") or {}).get("url", "")
    if "blocked" in url:
        result = {"verdict": "deny"}
    elif "redirect-me" in url:
        result = {"verdict": "redirect", "url": "https://safe.test/"}
    else:
        result = {"verdict": "allow"}
    print(json.dumps({"id": v.get("id"), "result": result}), flush=True)
"#;
    std::fs::write(&script, body).expect("write guest");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");
    script
}

impl Daemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let config_dir = home.join(".config").join("skiff");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        let guest = write_guest(dir.path());
        let port = free_port();
        std::fs::write(
            config_dir.join("config.kdl"),
            format!("server {{\n    port {port}\n}}\n"),
        )
        .expect("write config.kdl");
        let socket = dir.path().join("skiffd.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_skiffd"))
            .arg("run")
            .arg("--socket")
            .arg(&socket)
            .env("SKIFF_HOME", &home)
            .env("HOME", &home)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn skiffd run");
        let daemon = Self { child, dir, socket, port };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if skiff_ipc::Stream::connect(&daemon.socket).is_ok()
                && std::net::TcpStream::connect(("127.0.0.1", daemon.port)).is_ok()
            {
                let answer = daemon.call(json!({
                    "verb": "/hook_set",
                    "name": "probe",
                    "cmd": guest.display().to_string(),
                    "resident": true,
                    "idle_ttl": 0
                }));
                assert_eq!(answer["ok"], json!(true), "hook_set failed: {answer}");
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("skiffd never bound its socket and http port");
    }

    fn call(&self, request: Value) -> Value {
        let mut s = skiff_ipc::Stream::connect(&self.socket).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(20))).ok();
        writeln!(s, "{request}").expect("write");
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).expect("read");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad answer {line:?}: {e}"))
    }

    fn post(&self, path: &str, body: &Value) -> Value {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.port)).expect("http");
        stream.set_read_timeout(Some(Duration::from_secs(20))).ok();
        let payload = body.to_string();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        stream.write_all(request.as_bytes()).expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).expect("read");
        let text = String::from_utf8_lossy(&raw);
        let body = text.split_once("\r\n\r\n").expect("header end").1;
        serde_json::from_str(body).expect("json")
    }

    /// The resident guest starts asynchronously; poll until its verdict is live.
    fn wait_gate(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let answer = self.call(json!({"verb": "/before_navigate", "url": "https://blocked.test/x"}));
            if answer["verdict"] == json!("deny") {
                return answer;
            }
            assert!(Instant::now() < deadline, "gate never became live: {answer}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = &self.dir;
    }
}

#[test]
fn before_navigate_answers_from_the_host_on_both_carriers() {
    let daemon = Daemon::start();
    let denied = daemon.wait_gate();
    assert_eq!(denied["ok"], json!(true), "{denied}");
    assert_eq!(denied["blocked"], json!(true), "{denied}");
    assert_eq!(denied["by"], json!("probe"), "{denied}");

    let redirect = daemon.call(json!({"verb": "/before_navigate", "url": "https://redirect-me.test/"}));
    assert_eq!(redirect["verdict"], json!("redirect"), "{redirect}");
    assert_eq!(redirect["to"], json!("https://safe.test/"), "{redirect}");

    let allowed = daemon.call(json!({"verb": "/before_navigate", "url": "https://ok.test/"}));
    assert_eq!(allowed["verdict"], json!("allow"), "{allowed}");

    let http = daemon.post(
        "/before_navigate",
        &json!({"url": "https://blocked.test/via-http"}),
    );
    assert_eq!(http["verdict"], json!("deny"), "{http}");
    assert_eq!(http["by"], json!("probe"), "{http}");

    let missing = daemon.call(json!({"verb": "/before_navigate"}));
    assert_eq!(missing["ok"], json!(false), "{missing}");
    assert!(missing["err"].as_str().unwrap_or_default().contains("url"), "{missing}");
}
