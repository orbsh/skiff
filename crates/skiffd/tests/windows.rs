//! The reverse channel, end to end, with no browser in sight.
//!
//! A window is a client of the daemon (that is what makes the daemon able to reach it at all), so the
//! whole of `/focus_page` and `/reopen` can be exercised against a real `skiffd run` and a socket that
//! pretends to be a window: register, report what is held, receive frames, unregister. What this test
//! cannot cover is CEF raising the OS window — `focus_target` — which needs a real window and is
//! checked by hand.
//!
//! The test spawns the built binary rather than a copy of the dispatch path on purpose: the thing being
//! tested is the protocol over the socket (registration kept open, frames written down it, EOF meaning
//! gone), and none of that exists in-process.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A daemon on a socket nobody else has, in a data directory nobody else has.
struct Daemon {
    child: Child,
    dir: tempfile::TempDir,
    socket: PathBuf,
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
        let daemon = Self { child, dir, socket };
        // The socket appears when the listener is bound; connecting is the only readiness signal that
        // cannot lie (a bound socket already accepts a connect).
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if skiff_ipc::Stream::connect(&daemon.socket).is_ok() {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("skiffd never bound {}", daemon.socket.display());
    }

    /// One request on a connection of its own: the CLI's shape, and the shape a window sends when it is
    /// not registering.
    fn call(&self, request: Value) -> Value {
        let mut s = skiff_ipc::Stream::connect(&self.socket).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(20))).ok();
        writeln!(s, "{request}").expect("write");
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).expect("read");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad answer {line:?}: {e}"))
    }

    fn home(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A connection that has registered, i.e. a window: everything the daemon pushes arrives here.
struct Window {
    stream: skiff_ipc::Stream,
    reader: BufReader<skiff_ipc::Stream>,
    id: String,
}

impl Window {
    fn register(daemon: &Daemon, pid: u32) -> Self {
        let mut stream = skiff_ipc::Stream::connect(&daemon.socket).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(20))).ok();
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        writeln!(
            stream,
            "{}",
            json!({"verb": "/window_register", "pid": pid})
        )
        .expect("write");
        let answer = read(&mut reader);
        assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
        let id = answer
            .get("window")
            .and_then(Value::as_str)
            .expect("a window id")
            .to_string();
        Self { stream, reader, id }
    }

    fn send(&mut self, request: Value) {
        writeln!(self.stream, "{request}").expect("write");
    }

    /// Report what this window holds, and wait for the daemon to take the report: a report that was
    /// not applied would make the routing assertions below meaningless.
    fn report(&mut self, pages: &[(u64, &str)], console: bool) {
        self.report_as(pages, console, 0);
    }

    fn report_as(&mut self, pages: &[(u64, &str)], console: bool, instance: u32) {
        let rows: Vec<Value> = pages
            .iter()
            .map(|(page_id, target)| json!({"page_id": page_id, "target_id": target}))
            .collect();
        self.send(json!({"verb": "/window_pages", "console": console, "pages": rows, "instance": instance}));
        // The daemon pushes `/windows_changed` to console windows before answering the report; read
        // past that push to the reply.
        loop {
            let answer = read(&mut self.reader);
            if answer.get("verb") == Some(&json!("/windows_changed")) {
                continue;
            }
            assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
            return;
        }
    }

    /// The next frame the daemon pushed to this window, skipping the delta frames every write
    /// broadcasts to a console window, inventory pushes and transient `/message` notices. Tests that
    /// are about the click frames (`/focus_page`, `/tab_open`) ask for *that* frame; those streams
    /// have their own tests.
    fn frame(&mut self) -> Value {
        loop {
            let frame = read(&mut self.reader);
            if frame.get("verb") != Some(&json!("/delta"))
                && frame.get("verb") != Some(&json!("/message"))
                && frame.get("verb") != Some(&json!("/windows_changed"))
            {
                return frame;
            }
        }
    }

    /// The next frame as it arrives, delta frames included.
    fn raw_frame(&mut self) -> Value {
        read(&mut self.reader)
    }
}

fn read(reader: &mut BufReader<skiff_ipc::Stream>) -> Value {
    let mut line = String::new();
    reader.read_line(&mut line).expect("read a frame");
    serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad frame {line:?}: {e}"))
}

/// A row to click on: filed as a link, so it exists and is closed (a `closed_at` row is what `/reopen`
/// is for, and it is also what `/collect` produces without a browser).
fn filed(daemon: &Daemon, url: &str) -> u64 {
    let answer = daemon.call(json!({
        "verb": "/collect",
        "url": url,
        "title": "A row",
        "no_thumb": true,
    }));
    assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
    answer
        .get("page_id")
        .and_then(Value::as_u64)
        .expect("a page id")
}

#[test]
fn a_window_registers_reports_and_leaves() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 4242);
    let id = window.id.clone();

    // Registered: the daemon can name it, and it holds nothing yet.
    let listed = daemon.call(json!({"verb": "/windows"}));
    let rows = listed["windows"].as_array().expect("windows");
    assert_eq!(rows.len(), 1, "{listed}");
    assert_eq!(rows[0]["id"], json!(id));
    assert_eq!(rows[0]["pid"], json!(4242));

    // What it holds is what it reports, and the report replaces the last one.
    let page = filed(&daemon, "https://example.org/one");
    window.report(&[(page, "w7")], true);
    let listed = daemon.call(json!({"verb": "/windows"}));
    assert_eq!(listed["windows"][0]["console"], json!(true), "{listed}");
    assert_eq!(listed["windows"][0]["pages"][0]["page_id"], json!(page));
    assert_eq!(listed["windows"][0]["pages"][0]["target_id"], json!("w7"));

    // The registration is the connection: when it ends, the window is gone from the inventory.
    drop(window);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let listed = daemon.call(json!({"verb": "/windows"}));
        if listed["windows"].as_array().is_some_and(Vec::is_empty) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "registration survived its window: {listed}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = daemon.home();
}

#[test]
fn a_held_page_is_focused_by_the_window_that_holds_it() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 1);
    let page = filed(&daemon, "https://example.org/two");
    window.report(&[(page, "w3")], true);

    let answer = daemon.call(json!({"verb": "/focus_page", "page_id": page}));
    assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
    assert_eq!(answer["action"], json!("focus"));
    assert_eq!(answer["window"], json!(window.id));
    assert_eq!(answer["target_id"], json!("w3"));

    // The frame the window receives is an ordinary request, naming the tab to activate.
    let frame = window.frame();
    assert_eq!(frame["verb"], json!("/focus_page"));
    assert_eq!(frame["page_id"], json!(page));
    assert_eq!(frame["target_id"], json!("w3"));
}

#[test]
fn a_closed_row_is_reopened_in_a_window() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 1);
    // The console's window opens what nobody holds — that is why it reports `console`.
    window.report(&[], true);
    let page = filed(&daemon, "https://example.org/three");

    let answer = daemon.call(json!({"verb": "/reopen", "page_id": page}));
    assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
    assert_eq!(answer["action"], json!("open"), "{answer}");
    assert_eq!(answer["window"], json!(window.id));
    assert_eq!(answer["url"], json!("https://example.org/three"));

    let frame = window.frame();
    assert_eq!(frame["verb"], json!("/tab_open"));
    assert_eq!(frame["window"], json!(window.id));
    assert_eq!(frame["page_id"], json!(page));
    assert_eq!(frame["url"], json!("https://example.org/three"));
}

#[test]
fn a_write_pushes_a_delta_of_the_rows_it_moved() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 7);
    window.report(&[], true);

    // A write anywhere — here the CLI's own call — reaches a console window as a delta: the new row
    // arrives as one page, never as a re-read of the whole list.
    let page = filed(&daemon, "https://example.org/delta");
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/delta"), "{frame}");
    assert_eq!(frame["delta"]["gone"], json!([]), "{frame}");
    let rows = frame["delta"]["pages"].as_array().expect("pages");
    assert_eq!(rows.len(), 1, "{frame}");
    assert_eq!(rows[0]["id"], json!(page));

    // Delete: the row leaves as one `gone` id.
    let answer = daemon.call(json!({"verb": "/delete", "page_id": page}));
    assert_eq!(answer.get("ok"), Some(&json!(true)), "{answer}");
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/delta"), "{frame}");
    assert_eq!(frame["delta"]["gone"], json!([page]), "{frame}");
    assert_eq!(frame["delta"]["pages"], json!([]), "{frame}");
}

#[test]
fn a_setting_write_pushes_the_new_config_to_every_window() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 11);

    let answer =
        daemon.call(json!({ "verb": "/setting_set", "key": "hintOpacity", "value": "0.63" }));
    assert_eq!(answer["ok"], json!(true), "{answer}");

    // Every window — console or a plain page — is told the new config; nobody polls for it.
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/config_changed"), "{frame}");
    assert_eq!(frame["config"]["hintOpacity"], json!(0.63), "{frame}");
    let config = daemon.call(json!({ "verb": "/config" }));
    assert_eq!(config["config"]["hintOpacity"], json!(0.63), "{config}");
}

#[test]
fn an_adblock_write_pushes_the_effective_rules_to_every_window() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 13);

    let answer = daemon.call(json!({ "verb": "/adblock_set", "filter": "||ads.example^" }));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/adblock_changed"), "{frame}");
    let rules: Vec<&str> = frame["rules"]
        .as_array()
        .map(|list| list.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(rules.contains(&"||ads.example^"), "{frame}");

    // A disabled rule stays out of the effective list.
    let answer =
        daemon.call(json!({ "verb": "/adblock_set", "filter": "||ads.example^", "enabled": 0 }));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/adblock_changed"), "{frame}");
    let rules: Vec<&str> = frame["rules"]
        .as_array()
        .map(|list| list.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(!rules.contains(&"||ads.example^"), "{frame}");

    // Delete pushes the list without the rule.
    let answer = daemon.call(json!({ "verb": "/adblock_delete", "filter": "||ads.example^" }));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let frame = window.raw_frame();
    assert_eq!(frame["verb"], json!("/adblock_changed"), "{frame}");
}

#[test]
fn a_brief_files_itself_and_the_links_it_mentions() {
    let daemon = Daemon::start();
    let answer = daemon.call(json!({
        "verb": "/brief",
        "title": "Daily digest",
        "markdown": "# Notes\n\n[One](https://example.org/brief-one) and <https://example.org/brief-two>\n",
    }));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let page = answer["page_id"].as_u64().expect("page id");
    assert_eq!(answer["children"], json!(2), "{answer}");
    assert_eq!(answer["reused"], json!(0), "{answer}");
    let path = std::path::PathBuf::from(answer["path"].as_str().expect("path"));
    assert!(path.exists(), "{}", path.display());
    assert!(
        answer["url"]
            .as_str()
            .unwrap_or_default()
            .starts_with("file://")
    );

    // The row and its child links are in the store.
    let listed = daemon.call(json!({ "verb": "/page_get", "page_id": page }));
    assert_eq!(listed["page"]["title"], json!("Daily digest"), "{listed}");
    let all = daemon.call(json!({ "verb": "/ctx_pages" }));
    let rows = all["pages"].as_array().cloned().unwrap_or_default();
    let urls: Vec<&str> = rows.iter().filter_map(|r| r["url"].as_str()).collect();
    assert!(urls.contains(&"https://example.org/brief-one"), "{all}");
    assert!(urls.contains(&"https://example.org/brief-two"), "{all}");

    // A second brief mentioning an existing link reuses it instead of copying it.
    let again = daemon.call(json!({
        "verb": "/brief",
        "title": "Another digest",
        "markdown": "see https://example.org/brief-one\n",
    }));
    assert_eq!(again["ok"], json!(true), "{again}");
    assert_eq!(again["reused"], json!(1), "{again}");

    // brief_done marks the brief and its children in one act.
    let done = daemon.call(json!({ "verb": "/brief_done", "page_id": page }));
    assert_eq!(done["ok"], json!(true), "{done}");
    assert!(done["marked"].as_u64().unwrap_or(0) >= 3, "{done}");
}

#[test]
fn set_rank_accepts_the_negative_axis_and_page_rows_carry_it() {
    let daemon = Daemon::start();
    let opened = daemon
        .call(json!({"verb": "/page_open", "target_id": "w9", "url": "https://rank.example/"}));
    assert_eq!(opened["ok"], json!(true), "{opened}");
    let page = opened["page_id"].as_u64().expect("page id");
    let set =
        daemon.call(json!({"verb": "/set_rank", "page_id": page, "axis": "aversion", "value": 4}));
    assert_eq!(set["ok"], json!(true), "{set}");
    assert_eq!(set["value"], json!(4), "{set}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": page}));
    assert_eq!(got["page"]["aversion"], json!(4), "{got}");
    let bad =
        daemon.call(json!({"verb": "/set_rank", "page_id": page, "axis": "whine", "value": 1}));
    assert_eq!(bad["ok"], json!(false), "{bad}");
    assert!(
        bad["err"].as_str().unwrap_or_default().contains("aversion"),
        "{bad}"
    );
}

#[test]
fn set_comment_travels_in_page_reads() {
    let daemon = Daemon::start();
    let opened = daemon
        .call(json!({"verb": "/page_open", "target_id": "w9", "url": "https://comment.example/"}));
    assert_eq!(opened["ok"], json!(true), "{opened}");
    let page = opened["page_id"].as_u64().expect("page id");
    let set = daemon.call(json!({
        "verb": "/set_comment",
        "page_id": page,
        "comment": "  keep this\nsecond line  ",
    }));
    assert_eq!(set["ok"], json!(true), "{set}");
    assert_eq!(set["comment"], json!("keep this\nsecond line"), "{set}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": page}));
    assert_eq!(got["page"]["comment"], json!("keep this\nsecond line"), "{got}");
    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let row = all["pages"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == json!(page)))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(row["comment"], json!("keep this\nsecond line"), "{all}");

    let cleared = daemon.call(json!({"verb": "/set_comment", "page_id": page, "comment": ""}));
    assert_eq!(cleared["ok"], json!(true), "{cleared}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": page}));
    assert_eq!(got["page"]["comment"], json!(""), "{got}");

    let missing = daemon.call(json!({"verb": "/set_comment", "page_id": 999999, "comment": "x"}));
    assert_eq!(missing["ok"], json!(false), "{missing}");
}

#[test]
fn ctx_pages_title_filter_matches_titles_only() {
    let daemon = Daemon::start();
    let mut ids = Vec::new();
    for (i, (url, title)) in [
        ("https://example.com/logs/ago", "Monthly Notes"),
        ("https://example.com/one", "Chicago Trip"),
        ("https://example.com/two", "Santiago Guide"),
        ("https://example.com/three", "Django Notes"),
    ]
    .into_iter()
    .enumerate()
    {
        let opened = daemon.call(json!({
            "verb": "/page_open",
            "target_id": format!("w{}", i + 1),
            "url": url,
        }));
        assert_eq!(opened["ok"], json!(true), "{opened}");
        let page = opened["page_id"].as_u64().expect("page id");
        let set = daemon.call(json!({
            "verb": "/page_title",
            "page_id": page,
            "title": title,
        }));
        assert_eq!(set["ok"], json!(true), "{set}");
        ids.push((page, title));
    }
    let hit_ids = |q: &str| -> Vec<u64> {
        let answer = daemon.call(json!({ "verb": "/ctx_pages", "q": q }));
        assert_eq!(answer["ok"], json!(true), "{answer}");
        let mut got: Vec<u64> = answer["pages"]
            .as_array()
            .map(|rows| rows.iter().filter_map(|r| r["id"].as_u64()).collect())
            .unwrap_or_default();
        got.sort_unstable();
        got
    };
    let id_of = |title: &str| ids.iter().find(|(_, t)| *t == title).unwrap().0;
    let mut want = vec![id_of("Chicago Trip"), id_of("Santiago Guide")];
    want.sort_unstable();
    // The address contains "ago" (and "logs"), but only title matches count.
    assert_eq!(hit_ids("ago"), want);
    assert!(hit_ids("logs").is_empty());
    assert_eq!(hit_ids("chicago"), vec![id_of("Chicago Trip")]);
    assert_eq!(hit_ids("CHICAGO trip"), vec![id_of("Chicago Trip")]);
    assert!(hit_ids("zzzz").is_empty());
}

#[test]
fn closing_with_detach_clears_target_and_leaves_the_pinned_row_alone() {
    let daemon = Daemon::start();
    let opened = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w7",
        "url": "https://pinned.example/fails",
    }));
    assert_eq!(opened["ok"], json!(true), "{opened}");
    let page = opened["page_id"].as_u64().expect("page id");
    let pinned = daemon.call(json!({ "verb": "/set_pin", "page_id": page, "pinned": true }));
    assert_eq!(pinned["ok"], json!(true), "{pinned}");

    let closed = daemon.call(json!({
        "verb": "/page_close",
        "page_id": page,
        "detach": true,
    }));
    assert_eq!(closed["ok"], json!(true), "{closed}");
    let got = daemon.call(json!({ "verb": "/page_get", "page_id": page }));
    assert_eq!(got["page"]["closed"], json!(true), "{got}");
    assert_eq!(got["page"]["pinned"], json!(true), "{got}");
    assert_eq!(got["page"]["target_id"], json!(""), "{got}");
    assert_eq!(got["page"]["url"], json!("https://pinned.example/fails"), "{got}");

    // The same browser target opening another URL makes a new row, not an overwrite of the pinned one.
    let next = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w7",
        "url": "https://next.example/",
    }));
    assert_eq!(next["ok"], json!(true), "{next}");
    assert_ne!(next["page_id"].as_u64(), Some(page), "{next}");
    let got = daemon.call(json!({ "verb": "/page_get", "page_id": page }));
    assert_eq!(got["page"]["url"], json!("https://pinned.example/fails"), "{got}");
}

#[test]
fn set_progress_travels_in_page_reads() {
    let daemon = Daemon::start();
    let opened = daemon
        .call(json!({"verb": "/page_open", "target_id": "w9", "url": "https://read.example/book.pdf"}));
    assert_eq!(opened["ok"], json!(true), "{opened}");
    let page = opened["page_id"].as_u64().expect("page id");
    let set = daemon.call(json!({
        "verb": "/set_progress",
        "page_id": page,
        "locator": "pdf:3:0.5",
        "percent": 27.6,
    }));
    assert_eq!(set["ok"], json!(true), "{set}");
    assert_eq!(set["progress"], json!("pdf:3:0.5"), "{set}");
    assert_eq!(set["percent"], json!(28), "{set}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": page}));
    assert_eq!(got["page"]["progress"], json!("pdf:3:0.5"), "{got}");
    assert_eq!(got["page"]["percent"], json!(28), "{got}");
    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let row = all["pages"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == json!(page)))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(row["progress"], json!("pdf:3:0.5"), "{all}");

    let cleared = daemon.call(json!({
        "verb": "/set_progress",
        "page_id": page,
        "locator": "",
    }));
    assert_eq!(cleared["ok"], json!(true), "{cleared}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": page}));
    assert_eq!(got["page"]["progress"], json!(""), "{got}");
    let missing = daemon.call(json!({"verb": "/set_progress", "page_id": 999999, "locator": "x"}));
    assert_eq!(missing["ok"], json!(false), "{missing}");
}

#[test]
fn a_document_gets_one_unpinned_root_and_view_rows_under_it() {
    let daemon = Daemon::start();
    let url = "file:///home/reader/paper.pdf";
    let first = daemon.call(json!({"verb": "/page_open", "target_id": "w1", "url": url}));
    assert_eq!(first["ok"], json!(true), "{first}");
    let view1 = first["page_id"].as_u64().expect("view id");
    let root = first["root_id"].as_u64().expect("root id");
    assert_ne!(view1, root, "{first}");

    // The root is an ordinary row: not pinned, no browser target, and its title is the file name;
    // the view hangs under it.
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["pinned"], json!(false), "{got_root}");
    assert_eq!(got_root["page"]["url"], json!(url), "{got_root}");
    assert_eq!(got_root["page"]["title"], json!("paper.pdf"), "{got_root}");
    assert_eq!(got_root["page"]["target_id"], json!(""), "{got_root}");
    assert_eq!(got_root["page"]["parent_id"], json!(0), "{got_root}");
    let got_view = daemon.call(json!({"verb": "/page_get", "page_id": view1}));
    assert_eq!(got_view["page"]["parent_id"], json!(root), "{got_view}");
    assert_eq!(got_view["page"]["target_id"], json!("w1"), "{got_view}");
    assert_eq!(got_view["page"]["pinned"], json!(false), "{got_view}");

    // A second window (another browser target) opens a second view under the same root; the root
    // stays one row (opening the root row itself does not bind it to a target either).
    let second = daemon.call(json!({"verb": "/page_open", "target_id": "w2", "url": url}));
    assert_eq!(second["root_id"], json!(root), "{second}");
    let view2 = second["page_id"].as_u64().expect("view id");
    assert_ne!(view1, view2, "{second}");
    let got_view2 = daemon.call(json!({"verb": "/page_get", "page_id": view2}));
    assert_eq!(got_view2["page"]["parent_id"], json!(root), "{got_view2}");
    let via_root = daemon.call(json!({"verb": "/page_open", "target_id": "w3", "url": url, "page_id": root}));
    let view3 = via_root["page_id"].as_u64().expect("view id");
    assert_eq!(via_root["root_id"], json!(root), "{via_root}");
    assert_ne!(view3, root, "{via_root}");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["target_id"], json!(""), "{got_root}");

    // The reader's title lands on the root as well as the view.
    let titled = daemon.call(json!({
        "verb": "/page_title",
        "page_id": view1,
        "title": "Trace-based JIT",
    }));
    assert_eq!(titled["ok"], json!(true), "{titled}");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["title"], json!("Trace-based JIT"), "{got_root}");

    // Bookmarks create only the marked path, nested under the root, and reuse existing ancestors.
    let book = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view1,
        "path": ["Chapter 1", "Section A"],
        "locator": "pdf:3:0.5",
    }));
    assert_eq!(book["ok"], json!(true), "{book}");
    assert_eq!(book["created"], json!(2), "{book}");
    let section = book["page_id"].as_u64().expect("bookmark id");
    let chapter = daemon.call(json!({"verb": "/page_get", "page_id": section}))["page"]["parent_id"]
        .as_u64()
        .expect("chapter id");
    assert_ne!(chapter, root, "{book}");
    let got_chapter = daemon.call(json!({"verb": "/page_get", "page_id": chapter}));
    assert_eq!(got_chapter["page"]["title"], json!("Chapter 1"), "{got_chapter}");
    assert_eq!(got_chapter["page"]["parent_id"], json!(root), "{got_chapter}");
    let got_section = daemon.call(json!({"verb": "/page_get", "page_id": section}));
    assert_eq!(got_section["page"]["title"], json!("Section A"), "{got_chapter}");
    assert_eq!(got_section["page"]["parent_id"], json!(chapter), "{got_section}");
    assert_eq!(got_section["page"]["url"], json!(format!("{url}#skiff=pdf:3:0.5")), "{got_section}");
    assert_eq!(got_chapter["page"]["url"], json!(format!("{url}#skiff=pdf:3:0.5")), "{got_chapter}");

    let again = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view2,
        "path": ["Chapter 1", "Section A"],
        "locator": "pdf:3:0.5",
    }));
    assert_eq!(again["created"], json!(0), "{again}");
    assert_eq!(again["page_id"], json!(section), "{again}");
    let deeper = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view2,
        "path": ["Chapter 1", "Section B"],
        "locator": "pdf:4:0.0",
    }));
    assert_eq!(deeper["created"], json!(1), "{deeper}");
    assert_eq!(deeper["root_id"], json!(root), "{deeper}");

    // A non-document page is still an ordinary row.
    let plain = daemon.call(json!({"verb": "/page_open", "target_id": "w4", "url": "https://example.org/"}));
    let plain_id = plain["page_id"].as_u64().expect("plain id");
    let got_plain = daemon.call(json!({"verb": "/page_get", "page_id": plain_id}));
    assert_eq!(got_plain["page"]["parent_id"], json!(0), "{got_plain}");

    // A plain url opening while a document view row exists must not reuse/root-ify that row.
    let bad = daemon.call(json!({"verb": "/bookmark", "page_id": plain_id, "path": ["x"]}));
    assert_eq!(bad["ok"], json!(false), "{bad}");
}

#[test]
fn a_markdown_document_is_an_ebook_like_the_other_readers() {
    let daemon = Daemon::start();
    let url = "file:///home/reader/brief.md";
    let first = daemon.call(json!({"verb": "/page_open", "target_id": "w1", "url": url}));
    assert_eq!(first["ok"], json!(true), "{first}");
    let view = first["page_id"].as_u64().expect("view id");
    let root = first["root_id"].as_u64().expect("root id");
    assert_ne!(view, root, "{first}");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["pinned"], json!(false), "{got_root}");
    assert_eq!(got_root["page"]["url"], json!(url), "{got_root}");
    assert_eq!(got_root["page"]["title"], json!("brief.md"), "{got_root}");

    let book = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view,
        "path": ["Intro", "Why"],
        "locator": "md:2:0.2500",
    }));
    assert_eq!(book["ok"], json!(true), "{book}");
    assert_eq!(book["created"], json!(2), "{book}");
    let section = book["page_id"].as_u64().expect("bookmark id");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": section}));
    assert_eq!(got["page"]["url"], json!(format!("{url}#skiff=md:2:0.2500")), "{got}");
}

#[test]
fn a_document_root_is_an_ordinary_row_that_closes_and_deletes_with_its_views() {
    let daemon = Daemon::start();
    let url = "file:///home/reader/notes.md";
    let first = daemon.call(json!({"verb": "/page_open", "target_id": "w1", "url": url}));
    let view = first["page_id"].as_u64().expect("view id");
    let root = first["root_id"].as_u64().expect("root id");

    // Pin is a reader's mark on any row: the reader status bar pins a view row (a document child),
    // and the root stays unpinned.
    let pinned = daemon.call(json!({"verb": "/set_pin", "page_id": view, "pinned": true}));
    assert_eq!(pinned["ok"], json!(true), "{pinned}");
    assert_eq!(pinned["pinned"], json!(true), "{pinned}");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["pinned"], json!(false), "{got_root}");
    let unpinned = daemon.call(json!({"verb": "/set_pin", "page_id": view, "pinned": false}));
    assert_eq!(unpinned["ok"], json!(true), "{unpinned}");

    // A chapter row under the root, so the subtree delete has one outline entry to remove.
    let book = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view,
        "path": ["Chapter 1"],
        "locator": "md:1:0.0",
    }));
    assert_eq!(book["ok"], json!(true), "{book}");
    let chapter = book["page_id"].as_u64().expect("chapter id");

    // Closing the book's last view closes the root row with it.
    let closed = daemon.call(json!({"verb": "/page_close", "page_id": view}));
    assert_eq!(closed["closed"], json!(true), "{closed}");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["closed"], json!(true), "{got_root}");

    // Opening the document again revives the same root (dedupe is by url, no pin involved).
    let again = daemon.call(json!({"verb": "/page_open", "target_id": "w2", "url": url}));
    assert_eq!(again["root_id"], json!(root), "{again}");
    let view2 = again["page_id"].as_u64().expect("view id");
    let got_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(got_root["page"]["closed"], json!(false), "{got_root}");

    // Closing the root closes its open view row too (the book entry and its tabs go together).
    let closed_root = daemon.call(json!({"verb": "/close", "page_id": root}));
    assert_eq!(closed_root["ok"], json!(true), "{closed_root}");
    let got_view = daemon.call(json!({"verb": "/page_get", "page_id": view2}));
    assert_eq!(got_view["page"]["closed"], json!(true), "{got_view}");

    // Deleting the root deletes the whole book: chapters and view rows go with the entry.
    let deleted = daemon.call(json!({"verb": "/delete", "page_id": root}));
    assert_eq!(deleted["ok"], json!(true), "{deleted}");
    let gone_root = daemon.call(json!({"verb": "/page_get", "page_id": root}));
    assert_eq!(gone_root["ok"], json!(false), "{gone_root}");
    let gone_chapter = daemon.call(json!({"verb": "/page_get", "page_id": chapter}));
    assert_eq!(gone_chapter["ok"], json!(false), "{gone_chapter}");
    let gone_view = daemon.call(json!({"verb": "/page_get", "page_id": view2}));
    assert_eq!(gone_view["ok"], json!(false), "{gone_view}");
}

#[test]
fn a_chapter_row_focuses_a_live_view_and_jumps_to_its_locator() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 1);
    window.report_as(&[], false, 0);
    let opened = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w1",
        "url": "file:///home/reader/book.epub",
    }));
    let view = opened["page_id"].as_u64().expect("view id");
    let bookmarked = daemon.call(json!({
        "verb": "/bookmark",
        "page_id": view,
        "path": ["Chapter 2"],
        "locator": "epub:2:0.2500",
    }));
    let chapter = bookmarked["page_id"].as_u64().expect("chapter id");
    window.report_as(&[(view, "w1")], false, 0);

    // Clicking the chapter row raises the live view under the book and tells it the locator instead
    // of opening another tab.
    let answer = daemon.call(json!({"verb": "/focus_page", "page_id": chapter}));
    assert_eq!(answer["action"], json!("focus"), "{answer}");
    assert_eq!(answer["view_page_id"], json!(view), "{answer}");
    assert_eq!(answer["locator"], json!("epub:2:0.2500"), "{answer}");
    let frame = window.frame();
    assert_eq!(frame["verb"], json!("/focus_page"), "{frame}");
    assert_eq!(frame["page_id"], json!(view), "{frame}");
    assert_eq!(frame["target_id"], json!("w1"), "{frame}");
    assert_eq!(frame["locator"], json!("epub:2:0.2500"), "{frame}");

    // `/reopen` is the same click from the index's other branch.
    let answer = daemon.call(json!({"verb": "/reopen", "page_id": chapter}));
    assert_eq!(answer["action"], json!("focus"), "{answer}");
    assert_eq!(answer["view_page_id"], json!(view), "{answer}");
    let frame = window.frame();
    assert_eq!(frame["verb"], json!("/focus_page"), "{frame}");
    assert_eq!(frame["locator"], json!("epub:2:0.2500"), "{frame}");
}

#[test]
fn a_live_row_a_window_holds_is_focused_not_reopened() {
    let daemon = Daemon::start();
    let mut window = Window::register(&daemon, 1);
    // `/reopen` on a live row must look exactly like `/reopen` on a closed one: the row that is already
    // visible is raised, not opened a second time.
    let page = filed(&daemon, "https://example.org/four");
    window.report(&[(page, "w9")], false);

    let answer = daemon.call(json!({"verb": "/reopen", "page_id": page}));
    assert_eq!(answer["action"], json!("focus"), "{answer}");
    assert_eq!(answer["target_id"], json!("w9"));
    let frame = window.frame();
    assert_eq!(frame["verb"], json!("/focus_page"));
}

#[test]
fn window_instances_are_reported_and_pushed_to_consoles() {
    let daemon = Daemon::start();
    let mut main = Window::register(&daemon, 1);
    main.report_as(&[], true, 0);
    let page = filed(&daemon, "https://example.org/sidecar");

    let mut sidecar = Window::register(&daemon, 1);
    sidecar.report_as(&[(page, "w8")], false, 3);

    // The inventory names the instance, so `/windows` says where each page lives.
    let listed = daemon.call(json!({"verb": "/windows"}));
    let rows = listed["windows"].as_array().expect("windows");
    let side = rows
        .iter()
        .find(|w| w["id"] == json!(sidecar.id))
        .expect("sidecar row");
    assert_eq!(side["instance"], json!(3));
    assert_eq!(side["pages"][0]["page_id"], json!(page));

    // The console window is pushed the new inventory without polling (registration and report each
    // push; wait for the one carrying the reported instance).
    let frame = loop {
        let frame = main.raw_frame();
        if frame["verb"] == json!("/windows_changed")
            && frame["windows"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|w| w["id"] == json!(sidecar.id) && w["instance"] == json!(3))
            })
        {
            break frame;
        }
    };
    let windows = frame["windows"].as_array().expect("windows");
    assert!(
        windows
            .iter()
            .any(|w| w["id"] == json!(sidecar.id) && w["instance"] == json!(3)),
        "{frame}"
    );
    let _ = &mut sidecar;
}

#[test]
fn without_a_window_both_verbs_say_so() {
    let daemon = Daemon::start();
    let page = filed(&daemon, "https://example.org/five");

    let focus = daemon.call(json!({"verb": "/focus_page", "page_id": page}));
    assert_eq!(focus.get("ok"), Some(&json!(false)), "{focus}");
    assert!(
        focus["err"]
            .as_str()
            .unwrap_or_default()
            .contains("no window"),
        "{focus}"
    );

    let reopen = daemon.call(json!({"verb": "/reopen", "page_id": page}));
    assert_eq!(reopen.get("ok"), Some(&json!(false)), "{reopen}");
    assert!(
        reopen["err"]
            .as_str()
            .unwrap_or_default()
            .contains("no window"),
        "{reopen}"
    );

    // A page that does not exist is refused before any window is consulted.
    let missing = daemon.call(json!({"verb": "/reopen", "page_id": 999}));
    assert_eq!(missing.get("ok"), Some(&json!(false)), "{missing}");
    assert!(
        missing["err"]
            .as_str()
            .unwrap_or_default()
            .contains("no page"),
        "{missing}"
    );
}

#[test]
fn feed_add_keeps_entries_in_the_feed_view_and_opened_page_becomes_the_child_row() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind feed server");
    let addr = listener.local_addr().expect("feed addr");
    let server = std::thread::spawn(move || {
        for index in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept feed request");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            if index == 0 {
                let body = r#"<?xml version="1.0"?><rss version="2.0"><channel>
                    <title>Feed Test</title><link>https://feed.example/</link>
                    <item><title>One</title><link>https://feed.example/one</link><description>Summary one</description></item>
                    <item><title>Two</title><link>https://feed.example/two</link></item>
                </channel></rss>"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes());
            } else {
                assert!(
                    request.contains("if-none-match: \"v1\""),
                    "second request should be conditional: {request}"
                );
                let _ = stream.write_all(
                    b"HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });

    let daemon = Daemon::start();
    let feed_url = format!("http://{addr}/feed.xml");
    let added = daemon.call(json!({
        "verb": "/feed_add",
        "url": feed_url,
    }));
    assert_eq!(added["ok"], json!(true), "{added}");
    assert_eq!(added["title"], json!("Feed Test"), "{added}");
    assert_eq!(added["entries"], json!(2), "{added}");
    assert_eq!(added["new"], json!(2), "{added}");
    let source = added["page_id"].as_u64().expect("feed page id");

    // A feed is one page row: entries stay feed content, not page rows.
    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let rows = all["pages"].as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1, "{all}");
    assert_eq!(rows[0]["id"], json!(source), "{all}");
    assert_eq!(rows[0]["kind"], json!("rss"), "{all}");

    let view = daemon.call(json!({"verb": "/feed_view", "page_id": source}));
    assert_eq!(view["ok"], json!(true), "{view}");
    assert_eq!(view["entries"].as_array().map(|a| a.len()), Some(2), "{view}");
    assert_eq!(view["entries"][0]["title"], json!("One"), "{view}");
    assert_eq!(view["entries"][0]["summary"], json!("Summary one"), "{view}");

    // Opening an entry in a page creates the child row through the ordinary opener path.
    let source_target = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w1",
        "url": feed_url,
        "page_id": source,
    }));
    assert_eq!(source_target["ok"], json!(true), "{source_target}");
    let entry = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w2",
        "url": "https://feed.example/one",
        "opener_id": "w1",
    }));
    assert_eq!(entry["ok"], json!(true), "{entry}");
    let entry_id = entry["page_id"].as_u64().expect("entry page id");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": entry_id}));
    assert_eq!(got["page"]["parent_id"], json!(source), "{got}");
    assert_eq!(got["page"]["kind"], json!("web"), "{got}");

    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let rows = all["pages"].as_array().cloned().unwrap_or_default();
    let feed_rows: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|r| r["kind"] == json!("rss"))
        .collect();
    assert_eq!(feed_rows.len(), 1, "{all}");
    assert_eq!(rows.len(), 2, "{all}");

    let listed = daemon.call(json!({"verb": "/feed_list"}));
    assert_eq!(listed["feeds"][0]["entries"], json!(2), "{listed}");
    assert_eq!(listed["feeds"][0]["url"], json!(feed_url));

    let refreshed = daemon.call(json!({"verb": "/feed_refresh", "page_id": source}));
    assert_eq!(refreshed["ok"], json!(true), "{refreshed}");
    assert_eq!(refreshed["not_modified"], json!(true), "{refreshed}");
    let view = daemon.call(json!({"verb": "/feed_view", "page_id": source}));
    assert_eq!(view["entries"].as_array().map(|a| a.len()), Some(2), "{view}");
    server.join().expect("feed server joins");
}

#[test]
fn url_identity_is_one_row_per_url_in_the_context() {
    let daemon = Daemon::start();
    // Save door and open door resolve the same identity row: all rows, no pin test, no reader
    // branch (a document answers its root, covered at the end).
    let saved = filed(&daemon, "https://one.example/doc");
    let lookup = daemon.call(
        json!({"verb": "/page_for_url", "url": "https://one.example/doc#frag"}),
    );
    assert_eq!(lookup["page_id"], json!(saved), "{lookup}");
    assert_eq!(lookup["live"], json!(false), "{lookup}");
    let collect = daemon.call(json!({
        "verb": "/collect",
        "url": "https://one.example/doc#again",
        "title": "T",
        "no_thumb": true,
    }));
    assert_eq!(collect["page_id"], json!(saved), "{collect}");

    // Opening it lands the saved row (revives under its own id), not a second row.
    let opened = daemon.call(
        json!({"verb": "/page_open", "target_id": "w1", "url": "https://one.example/doc"}),
    );
    assert_eq!(opened["page_id"], json!(saved), "{opened}");
    let lookup = daemon.call(
        json!({"verb": "/page_for_url", "url": "https://one.example/doc"}),
    );
    assert_eq!(lookup["page_id"], json!(saved), "{lookup}");
    assert_eq!(lookup["live"], json!(true), "{lookup}");

    // A tab landing on the live url again still resolves to the one row.
    let again = daemon.call(
        json!({"verb": "/page_open", "target_id": "w2", "url": "https://one.example/doc#top"}),
    );
    assert_eq!(again["page_id"], json!(saved), "{again}");
    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let same: Vec<&Value> = all["pages"]
        .as_array()
        .expect("pages")
        .iter()
        .filter(|r| {
            r["url"]
                .as_str()
                .is_some_and(|u| u.starts_with("https://one.example/doc"))
        })
        .collect();
    assert_eq!(same.len(), 1, "{all}");

    // In-tab navigation landing on a closed row takes that row over: the tab's previous row
    // closes (the tab left it), the closed row revives under its own id, no third row appears.
    let other = filed(&daemon, "https://two.example/page");
    let first = daemon.call(
        json!({"verb": "/page_open", "target_id": "w3", "url": "https://three.example/x"}),
    );
    let previous = first["page_id"].as_u64().expect("previous row");
    let landed = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w3",
        "url": "https://two.example/page",
        "page_id": previous,
    }));
    assert_eq!(landed["page_id"], json!(other), "{landed}");
    let prev = daemon.call(json!({"verb": "/page_get", "page_id": previous}));
    assert_eq!(prev["page"]["closed"], json!(true), "{prev}");
    let got = daemon.call(json!({"verb": "/page_get", "page_id": other}));
    assert_eq!(got["page"]["closed"], json!(false), "{got}");
    assert_eq!(got["page"]["target_id"], json!("w3"), "{got}");
    let all = daemon.call(json!({"verb": "/ctx_pages"}));
    let dup: Vec<&Value> = all["pages"]
        .as_array()
        .expect("pages")
        .iter()
        .filter(|r| r["url"] == json!("https://two.example/page"))
        .collect();
    assert_eq!(dup.len(), 1, "{all}");

    // A document answers its root from the same lookup: the reader's rule is that the identity
    // row is the root, not a separate exclusion.
    let doc = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w4",
        "url": "file:///home/reader/one.md",
    }));
    let root = doc["root_id"].as_u64().expect("doc root");
    let lookup = daemon.call(json!({
        "verb": "/page_for_url",
        "url": "file:///home/reader/one.md#skiff=md:1:0",
    }));
    assert_eq!(lookup["page_id"], json!(root), "{lookup}");
}

/// Capture completion is reported to the event log: the markdown worker's callback appends
/// `skiff:md_ready` (house page snapshot + artifact fields) and `/page_event` is the same door
/// for a worker's thumbnail report (`skiff:thumbnail_ready`).
#[test]
fn capture_completion_lands_in_the_event_log() {
    let daemon = Daemon::start();
    let opened = daemon.call(json!({
        "verb": "/page_open",
        "target_id": "w1",
        "url": "file:///tmp/plain.txt",
        "title": "Plain",
    }));
    let page_id = opened["page_id"].as_u64().expect("page row");
    let queued = daemon.call(json!({
        "verb": "/page_md_capture",
        "page_id": page_id,
        "url": "file:///tmp/plain.txt",
        "title": "Plain",
        "markdown": "# Heading\n\nbody text",
        "assets": [],
    }));
    assert_eq!(queued["queued"], json!(true), "{queued}");

    let find = |daemon: &Daemon, kind: &str| -> Option<Value> {
        let answer = daemon.call(json!({"verb": "/events", "cursor": 0, "limit": 200}));
        answer["events"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["kind"] == json!(kind)).cloned())
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut md = None;
    while Instant::now() < deadline && md.is_none() {
        md = find(&daemon, "skiff:md_ready");
        if md.is_none() {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    let md = md.expect("skiff:md_ready never reached the event log");
    let snap = &md["args"];
    assert_eq!(snap["kind"], json!("skiff:md_ready"), "{md}");
    assert_eq!(snap["page_id"], json!(page_id), "{md}");
    assert_eq!(snap["url"], json!("file:///tmp/plain.txt"), "{md}");
    assert_eq!(snap["title"], json!("Plain"), "{md}");
    assert!(snap.get("ctx").is_some(), "{md}");
    assert_eq!(
        snap["bytes"],
        json!("# Heading\n\nbody text".len()),
        "{md}"
    );
    assert!(
        snap["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("index.md")),
        "{md}"
    );

    let reported = daemon.call(json!({
        "verb": "/page_event",
        "kind": "skiff:thumbnail_ready",
        "page_id": page_id,
        "extra": {
            "path": "/tmp/thumb.webp",
            "background": "#ffffff",
            "colors": ["#000000"],
        },
    }));
    assert_eq!(reported["ok"], json!(true), "{reported}");
    let thumb = find(&daemon, "skiff:thumbnail_ready")
        .expect("skiff:thumbnail_ready missing from the event log");
    let snap = &thumb["args"];
    assert_eq!(snap["page_id"], json!(page_id), "{thumb}");
    assert_eq!(snap["path"], json!("/tmp/thumb.webp"), "{thumb}");
    assert_eq!(snap["background"], json!("#ffffff"), "{thumb}");
    assert_eq!(snap["colors"], json!(["#000000"]), "{thumb}");
}

#[test]
fn page_close_family_answers_open_siblings_parent_and_parents_siblings() {
    let daemon = Daemon::start();
    let parent = daemon.call(json!({
        "verb": "/page_open", "target_id": "w1", "url": "https://tree.example/parent",
    }));
    let parent_id = parent["page_id"].as_u64().expect("parent page id");
    let child_a = daemon.call(json!({
        "verb": "/page_open", "target_id": "w2", "url": "https://tree.example/a",
        "opener_id": "w1",
    }));
    let child_a_id = child_a["page_id"].as_u64().expect("child a page id");
    let child_b = daemon.call(json!({
        "verb": "/page_open", "target_id": "w3", "url": "https://tree.example/b",
        "opener_id": "w1",
    }));
    let child_b_id = child_b["page_id"].as_u64().expect("child b page id");
    let uncle = daemon.call(json!({
        "verb": "/page_open", "target_id": "w4", "url": "https://tree.example/uncle",
    }));
    let uncle_id = uncle["page_id"].as_u64().expect("uncle page id");

    let got = daemon.call(json!({
        "verb": "/page_close_family", "page_id": child_a_id,
        "open": [child_b_id, parent_id, uncle_id, 0],
    }));
    assert_eq!(got["ok"], json!(true), "{got}");
    assert_eq!(got["parent_id"], json!(parent_id), "{got}");
    assert_eq!(got["siblings"], json!([child_b_id]), "{got}");
    assert_eq!(got["parent_siblings"], json!([uncle_id]), "{got}");

    // Parent and sibling closed/not open: only the parent's open sibling remains.
    let got = daemon.call(json!({
        "verb": "/page_close_family", "page_id": child_a_id, "open": [uncle_id],
    }));
    assert_eq!(got["parent_id"], json!(parent_id), "{got}");
    assert_eq!(got["siblings"], json!([]), "{got}");
    assert_eq!(got["parent_siblings"], json!([uncle_id]), "{got}");
}
