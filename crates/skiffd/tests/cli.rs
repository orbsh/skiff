//! The CLI's five new commands (`open`, `ui`, `ctx`, `tag`, `adblock`) as a real client of a real
//! daemon: one socket, the same verbs the console and the windows speak.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Daemon {
    child: Child,
    _dir: tempfile::TempDir,
    home: PathBuf,
    runtime: PathBuf,
    socket: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let runtime = dir.path().join("run");
        let config_dir = home.join(".config").join("skiff");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::create_dir_all(&runtime).expect("runtime dir");
        std::fs::write(
            config_dir.join("config.kdl"),
            "server {\n    port \"off\"\n}\n",
        )
        .expect("write config.kdl");
        let socket = runtime.join("skiffd.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_skiffd"))
            .arg("run")
            .env("SKIFF_HOME", &home)
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &runtime)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn skiffd run");
        let daemon = Self {
            child,
            _dir: dir,
            home,
            runtime,
            socket,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if skiff_ipc::Stream::connect(&daemon.socket).is_ok() {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("daemon never bound its socket");
    }

    fn command(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_skiffd"))
            .args(args)
            .env("SKIFF_HOME", &self.home)
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .output()
            .expect("run skiffd")
    }

    fn cli(&self, args: &[&str]) -> (bool, Value, String) {
        let out = self.command(args);
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let value: Value = if out.status.success() {
            serde_json::from_str(stdout.trim())
                .unwrap_or_else(|e| panic!("stdout {stdout:?} is not JSON: {e}"))
        } else {
            Value::Null
        };
        (out.status.success(), value, stderr)
    }

    fn register_window(&self) -> (skiff_ipc::Stream, BufReader<skiff_ipc::Stream>) {
        let mut stream = skiff_ipc::Stream::connect(&self.socket).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        writeln!(stream, "{}", json!({"verb": "/window_register", "pid": 42})).expect("write");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read register answer");
        let answer: Value = serde_json::from_str(line.trim()).expect("register json");
        assert_eq!(answer["ok"], json!(true), "{answer}");
        (stream, reader)
    }

    fn read_frame(reader: &mut BufReader<skiff_ipc::Stream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read frame");
        serde_json::from_str(line.trim()).expect("frame json")
    }
}

#[test]
fn cli_tag_ctx_and_adblock_speak_the_daemon_socket() {
    let daemon = Daemon::start();

    let (ok, sit, err) = daemon.cli(&["tag", "add", "situation"]);
    assert!(ok, "{err}");
    let sit_id = sit["tag_id"].as_u64().expect("situation id");
    let (ok, work, err) = daemon.cli(&["tag", "add", "work", "--parent", &sit_id.to_string()]);
    assert!(ok, "{err}");
    let work_id = work["tag_id"].as_u64().expect("work id");

    let (ok, forest, err) = daemon.cli(&["tag", "show"]);
    assert!(ok, "{err}");
    assert_eq!(forest["ok"], json!(true), "{forest}");
    assert!(forest["forest"].is_array(), "{forest}");

    let (ok, answer, err) = daemon.cli(&["ctx"]);
    assert!(ok, "{err}");
    assert_eq!(answer["current"], json!("inbox"), "{answer}");
    assert_eq!(answer["contexts"], json!(["work"]), "{answer}");

    let (ok, answer, err) = daemon.cli(&["ctx", "work"]);
    assert!(ok, "{err}");
    assert_eq!(answer["ctx"], json!("work"), "{answer}");
    let (ok, answer, err) = daemon.cli(&["ctx"]);
    assert!(ok, "{err}");
    assert_eq!(answer["current"], json!("work"), "{answer}");

    let (ok, answer, err) = daemon.cli(&["adblock", "add", "||ads.example^", "--note", "test"]);
    assert!(ok, "{err}");
    assert_eq!(answer["created"], json!(true), "{answer}");
    let (ok, rules, err) = daemon.cli(&["adblock", "list"]);
    assert!(ok, "{err}");
    assert!(
        rules["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .any(|r| r["filter"] == json!("||ads.example^")),
        "{rules}"
    );
    let (ok, answer, err) = daemon.cli(&["adblock", "remove", "||ads.example^"]);
    assert!(ok, "{err}");
    assert_eq!(answer["deleted"], json!(true), "{answer}");

    let failed = daemon.command(&["ctx", "no-such-leaf"]);
    assert!(!failed.status.success(), "unknown ctx must fail");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("no situation leaf"), "{stderr}");

    // Reuse the child cleanly: the tag rename/move/remove surface shares the same verb table.
    let (ok, answer, err) = daemon.cli(&["tag", "rename", &work_id.to_string(), "office"]);
    assert!(ok, "{err}");
    assert_eq!(answer["name"], json!("office"), "{answer}");
    let (ok, answer, err) = daemon.cli(&["tag", "move", &work_id.to_string(), "--parent", "-1"]);
    assert!(ok, "{err}");
    assert_eq!(answer["parent_id"], json!(-1), "{answer}");
    let (ok, answer, err) = daemon.cli(&["tag", "remove", &work_id.to_string()]);
    assert!(ok, "{err}");
    assert_eq!(answer["tag_id"], json!(work_id), "{answer}");
}

#[test]
fn cli_open_and_ui_route_frames_to_a_registered_window() {
    let daemon = Daemon::start();
    let (stream, mut reader) = daemon.register_window();

    let (ok, answer, err) = daemon.cli(&["open", "https://example.org/open"]);
    assert!(ok, "{err}");
    assert_eq!(answer["window"], json!("w1"), "{answer}");
    let frame = Daemon::read_frame(&mut reader);
    assert_eq!(frame["verb"], json!("/tab_open"), "{frame}");
    assert_eq!(frame["url"], json!("https://example.org/open"), "{frame}");
    assert_eq!(frame["window"], json!("w1"), "{frame}");

    let (ok, answer, err) = daemon.cli(&["ui", "tag"]);
    assert!(ok, "{err}");
    assert_eq!(answer["view"], json!("tag"), "{answer}");
    let frame = Daemon::read_frame(&mut reader);
    assert_eq!(frame["verb"], json!("/console_view"), "{frame}");
    assert_eq!(frame["view"], json!("tag"), "{frame}");

    // Closing the registration (stream drop) leaves the caller with the daemon's refusal, not a hang.
    drop(reader);
    drop(stream);
    let failed = daemon.command(&["open", "https://example.org/again"]);
    assert!(!failed.status.success(), "no window must be an error");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("no window is registered"), "{stderr}");
}
