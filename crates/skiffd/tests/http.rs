//! The loopback HTTP/JSON listener, end to end against a real `skiffd run`: verbs by POST, config by
//! GET, `/open` routed to a registered window, and the event stream over a WebSocket upgrade.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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

impl Daemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let config_dir = home.join(".config").join("skiff");
        std::fs::create_dir_all(&config_dir).expect("config dir");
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
        let daemon = Self {
            child,
            dir,
            socket,
            port,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if skiff_ipc::Stream::connect(&daemon.socket).is_ok()
                && std::net::TcpStream::connect(("127.0.0.1", daemon.port)).is_ok()
            {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("skiffd never bound its socket and http port");
    }

    fn register_window(&self) -> (skiff_ipc::Stream, BufReader<skiff_ipc::Stream>) {
        let mut stream = skiff_ipc::Stream::connect(&self.socket).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .ok();
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        writeln!(stream, "{}", json!({"verb": "/window_register", "pid": 42})).expect("write");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        let answer: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(answer["ok"], json!(true), "{answer}");
        (stream, reader)
    }

    fn post(&self, path: &str, body: Option<&Value>) -> (u16, Value) {
        self.request("POST", path, body)
    }

    fn get(&self, path: &str) -> (u16, Value) {
        self.request("GET", path, None)
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.port)).expect("http");
        stream.set_read_timeout(Some(Duration::from_secs(20))).ok();
        let payload = body.map(Value::to_string).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        stream.write_all(request.as_bytes()).expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).expect("read");
        let text = String::from_utf8_lossy(&raw);
        let (head, body) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("no header separator in {text:?}"));
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let value: Value =
            serde_json::from_str(body).unwrap_or_else(|e| panic!("bad json {body:?}: {e}"));
        (status, value)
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
fn http_carries_the_verb_table_and_config_is_readable() {
    let daemon = Daemon::start();
    let (status, config) = daemon.get("/config");
    assert_eq!(status, 200, "{config}");
    assert_eq!(config["ok"], json!(true), "{config}");
    assert!(config["config"].is_object(), "{config}");
    assert_eq!(config["config"]["server"]["port"], json!(daemon.port), "{config}");

    let (status, brief) = daemon.post(
        "/brief",
        Some(&json!({
            "title": "HTTP digest",
            "markdown": "hello from [http](https://example.org/http-link)\n",
        })),
    );
    assert_eq!(status, 200, "{brief}");
    assert_eq!(brief["ok"], json!(true), "{brief}");
    assert_eq!(brief["children"], json!(1), "{brief}");

    let (status, status_answer) = daemon.get("/status");
    assert_eq!(status, 200, "{status_answer}");
    assert_eq!(status_answer["ok"], json!(true), "{status_answer}");

    // Unknown paths are refused; malformed JSON is a 400 with an answer, not a dropped connection.
    let (status, unknown) = daemon.post("/no_such_verb", None);
    assert_eq!(status, 200, "{unknown}");
    let (status, bad) = daemon.request("POST", "/brief", Some(&json!([1, 2, 3])));
    assert_eq!(status, 400, "{bad}");
}

#[test]
fn open_over_http_routes_tab_open_to_the_registered_window() {
    let daemon = Daemon::start();
    let (status, none) = daemon.post("/open", Some(&json!({ "url": "https://example.org/open" })));
    assert_eq!(status, 200, "{none}");
    assert_eq!(none["ok"], json!(false), "{none}");
    assert!(none["err"].as_str().unwrap_or_default().contains("no window"), "{none}");

    let (_stream, mut reader) = daemon.register_window();
    let (status, opened) = daemon.post("/open", Some(&json!({ "url": "https://example.org/open" })));
    assert_eq!(status, 200, "{opened}");
    assert_eq!(opened["ok"], json!(true), "{opened}");
    assert_eq!(opened["url"], json!("https://example.org/open"));
    let window = opened["window"].as_str().expect("window id");

    let mut line = String::new();
    reader.read_line(&mut line).expect("frame");
    let frame: Value = serde_json::from_str(&line).expect("frame json");
    assert_eq!(frame["verb"], json!("/tab_open"), "{frame}");
    assert_eq!(frame["window"], json!(window), "{frame}");
    assert_eq!(frame["url"], json!("https://example.org/open"), "{frame}");
}

#[test]
fn fill_password_fails_closed_without_a_declaring_guest() {
    let daemon = Daemon::start();
    let (status, answer) = daemon.post(
        "/fill_password",
        Some(&json!({"url": "https://example.org/login", "user_hint": "me"})),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["ok"], json!(false), "{answer}");
    assert!(
        answer["err"]
            .as_str()
            .unwrap_or("")
            .contains("no extension declares skiff:fill_password"),
        "{answer}"
    );
    let (_, missing) = daemon.post("/fill_password", Some(&json!({})));
    assert_eq!(missing["ok"], json!(false), "{missing}");
    assert!(missing["err"].as_str().unwrap_or("").contains("need url"), "{missing}");
}

#[test]
fn exec_js_forwards_to_the_browser_process_and_returns_its_answer() {
    let daemon = Daemon::start();
    let host_socket = skiffd::exec::browser_socket(&daemon.socket);
    let listener = skiff_ipc::Listener::bind(&host_socket).expect("bind fake browser socket");
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok(mut stream) = listener.accept() else {
                return;
            };
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            reader.read_line(&mut line).expect("read exec request");
            let request: Value = serde_json::from_str(&line).expect("request json");
            assert_eq!(request["verb"], json!("/exec_js"), "{request}");
            assert_eq!(request["code"], json!("6 * 7"), "{request}");
            assert_eq!(request["page_id"], json!(12), "{request}");
            writeln!(stream, "{}", json!({"ok": true, "result": 42})).expect("write answer");
        }
    });

    let (status, answered) = daemon.post("/exec_js", Some(&json!({"code": "6 * 7", "page_id": 12})));
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["ok"], json!(true), "{answered}");
    assert_eq!(answered["result"], json!(42), "{answered}");

    // The same verb over the unix socket takes the identical path.
    let mut socket = skiff_ipc::Stream::connect(&daemon.socket).expect("connect daemon");
    socket.set_read_timeout(Some(Duration::from_secs(20))).ok();
    writeln!(
        socket,
        "{}",
        json!({"verb": "/exec_js", "code": "6 * 7", "page_id": 12})
    )
    .expect("write socket exec_js");
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line).expect("read socket answer");
    let value: Value = serde_json::from_str(&line).expect("answer json");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["result"], json!(42), "{value}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_streams_new_event_rows() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let daemon = Daemon::start();
    let port = daemon.port;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/events"))
        .await
        .expect("ws connect");

    // A page-open write emits `skiff:page_open` into the event log and wakes the stream.
    let socket = daemon.socket.clone();
    tokio::task::spawn_blocking(move || {
        let mut s = skiff_ipc::Stream::connect(&socket).expect("connect");
        writeln!(
            s,
            "{}",
            json!({"verb": "/page_open", "target_id": "w77", "url": "https://example.org/event-test"})
        )
        .expect("write");
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).expect("read");
    })
    .await
    .expect("spawn_blocking");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut found = false;
    while tokio::time::Instant::now() < deadline {
        let next = tokio::time::timeout(Duration::from_millis(500), ws.next()).await;
        let Ok(Some(Ok(Message::Text(text)))) = next else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).expect("ws json");
        if value["type"] == json!("events") {
            let events = value["events"].as_array().cloned().unwrap_or_default();
            if events.iter().any(|e| {
                e["kind"] == json!("skiff:page_open")
                    && e["args"]["url"] == json!("https://example.org/event-test")
            }) {
                found = true;
                break;
            }
        }
    }
    assert!(found, "the page_open event never arrived over the websocket");
}
