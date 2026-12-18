//! What `/session` answers: the store's open rows merged with the set the browser process held.
//!
//! The gap this pins was silent: closing a window cleanly closes every row it held, so `/session` (open
//! rows only) answered nothing after every clean quit and the next start fell back to the index. The set
//! of pages that were open is a fact about the session, so the browser process reports it while it runs
//! (`/session_hold`) and this daemon — the store's only writer — keeps it in one state slot.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use serde_json::{Value, json};
use skiff_store::SkiffStore;
use skiffd::verbs::Verbs;

/// A dispatcher over a store of its own: the daemon's verb surface, without the socket.
fn verbs() -> (tempfile::TempDir, Verbs) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SkiffStore::open(dir.path()).expect("store");
    let verbs = Verbs::new(store, json!({}), dir.path().to_path_buf());
    (dir, verbs)
}

fn call(verbs: &mut Verbs, request: Value) -> Value {
    let answer = verbs.dispatch(&request.to_string());
    serde_json::from_str(&answer).expect("an answer is JSON")
}

/// The ids `/session` names, in the order it names them.
fn session_ids(verbs: &mut Verbs) -> Vec<u64> {
    let answer = call(verbs, json!({ "verb": "/session" }));
    answer
        .get("pages")
        .and_then(Value::as_array)
        .expect("pages")
        .iter()
        .map(|row| row.get("id").and_then(Value::as_u64).expect("id"))
        .collect()
}

/// Two pages opened in a window, as the browser reports them, and the ids the store gave them.
fn open_two(verbs: &mut Verbs) -> (u64, u64) {
    let first = call(
        verbs,
        json!({ "verb": "/page_open", "target_id": "w1", "url": "https://a.test/one" }),
    );
    let second = call(
        verbs,
        json!({ "verb": "/page_open", "target_id": "w2", "url": "https://b.test/two" }),
    );
    (
        first.get("page_id").and_then(Value::as_u64).expect("first"),
        second
            .get("page_id")
            .and_then(Value::as_u64)
            .expect("second"),
    )
}

fn hold(verbs: &mut Verbs, pages: &[(u64, &str, &str)]) {
    let pages: Vec<Value> = pages
        .iter()
        .map(|(id, url, title)| json!({ "id": id, "url": url, "title": title }))
        .collect();
    let answer = call(verbs, json!({ "verb": "/session_hold", "pages": pages }));
    assert_eq!(
        answer.get("ok").and_then(Value::as_bool),
        Some(true),
        "the hold is written: {answer}"
    );
}

#[test]
fn an_empty_store_opens_the_index() {
    let (_d, mut verbs) = verbs();
    assert!(session_ids(&mut verbs).is_empty(), "nothing to restore");
}

#[test]
fn a_clean_quit_restores_the_pages_that_were_on_screen() {
    let (_d, mut verbs) = verbs();
    let (one, two) = open_two(&mut verbs);
    hold(
        &mut verbs,
        &[
            (one, "https://a.test/one", "One"),
            (two, "https://b.test/two", "Two"),
        ],
    );

    // What a window does on its way out: every row it held is closed, so the store says nothing is open.
    for id in [one, two] {
        call(&mut verbs, json!({ "verb": "/page_close", "page_id": id }));
    }

    assert_eq!(
        session_ids(&mut verbs),
        vec![one, two],
        "the rows are closed, the session is not: the hold is what comes back"
    );
}

#[test]
fn the_hold_is_the_spine_and_open_rows_it_does_not_name_follow() {
    let (_d, mut verbs) = verbs();
    let (one, two) = open_two(&mut verbs);
    // A page filed by `save`, or opened while the browser process was not running: an open row nobody
    // held. It must still be restorable, after the pages the session actually had on screen.
    let filed = call(
        &mut verbs,
        json!({ "verb": "/page_open", "target_id": "w9", "url": "https://c.test/three" }),
    );
    let filed = filed.get("page_id").and_then(Value::as_u64).expect("filed");

    hold(&mut verbs, &[(two, "https://b.test/two", "Two")]);

    assert_eq!(
        session_ids(&mut verbs),
        vec![two, one, filed],
        "the hold's order first, then the rows it does not name in opened order"
    );
}

#[test]
fn a_page_closed_by_capital_z_is_marked_unread() {
    let (_d, mut verbs) = verbs();
    let (one, _two) = open_two(&mut verbs);
    // Start from a read row: capital Z closes it and clears the read mark.
    call(&mut verbs, json!({ "verb": "/mark_done", "page_id": one }));
    let before = call(&mut verbs, json!({ "verb": "/page_get", "page_id": one }))["page"].clone();
    assert_eq!(before.get("read").and_then(Value::as_bool), Some(true));

    let closed = call(
        &mut verbs,
        json!({ "verb": "/page_close", "page_id": one, "mark_read": false, "mark_unread": true }),
    );
    assert_eq!(closed.get("closed").and_then(Value::as_bool), Some(true));
    let answer = call(&mut verbs, json!({ "verb": "/page_get", "page_id": one }));
    let row = answer.get("page").expect("page");
    assert_eq!(row.get("closed").and_then(Value::as_bool), Some(true));
    assert_eq!(row.get("read").and_then(Value::as_bool), Some(false));
    assert_eq!(row.get("done_at").and_then(Value::as_u64), Some(0));
}

#[test]
fn a_page_closed_by_lowercase_z_marks_read() {
    let (_d, mut verbs) = verbs();
    let (one, _two) = open_two(&mut verbs);
    let closed = call(
        &mut verbs,
        json!({ "verb": "/page_close", "page_id": one, "mark_read": true }),
    );
    assert_eq!(closed.get("closed").and_then(Value::as_bool), Some(true));
    let answer = call(&mut verbs, json!({ "verb": "/page_get", "page_id": one }));
    let row = answer.get("page").expect("page");
    assert_eq!(row.get("closed").and_then(Value::as_bool), Some(true));
    assert_eq!(row.get("read").and_then(Value::as_bool), Some(true));
    assert_ne!(row.get("done_at").and_then(Value::as_u64), Some(0));
}

#[test]
fn a_page_closed_by_name_leaves_the_session() {
    let (_d, mut verbs) = verbs();
    let (one, two) = open_two(&mut verbs);
    hold(
        &mut verbs,
        &[
            (one, "https://a.test/one", "One"),
            (two, "https://b.test/two", "Two"),
        ],
    );

    let closed = call(&mut verbs, json!({ "verb": "/close", "page_id": one }));
    assert_eq!(closed.get("ok").and_then(Value::as_bool), Some(true));

    assert_eq!(
        session_ids(&mut verbs),
        vec![two],
        "the reader closed that page, so the next start must not bring it back"
    );
}

#[test]
fn a_hold_carries_only_what_a_restore_can_use() {
    let (_d, mut verbs) = verbs();
    // Chrome (`skiff://`), nothing (`about:blank`) and an entry with no row are not pages to restore.
    hold(
        &mut verbs,
        &[
            (7, "skiff://panel/", "the console"),
            (8, "about:blank", ""),
            (0, "https://d.test/four", "no row"),
        ],
    );
    assert!(
        session_ids(&mut verbs).is_empty(),
        "nothing in this hold is a page a reader went to"
    );
}

#[test]
fn a_session_restores_windows_by_instance() {
    let (_d, mut verbs) = verbs();
    let (one, two) = open_two(&mut verbs);
    let three = call(
        &mut verbs,
        json!({ "verb": "/page_open", "target_id": "w3", "url": "https://c.test/three" }),
    );
    let three = three.get("page_id").and_then(Value::as_u64).expect("three");
    let held = call(
        &mut verbs,
        json!({
            "verb": "/session_hold",
            "windows": [
                { "instance": 0, "console": true, "tabs": [
                    { "id": one, "url": "https://a.test/one", "title": "One" },
                    { "id": two, "url": "https://b.test/two", "title": "Two" },
                ]},
                { "instance": 2, "console": false, "tabs": [
                    { "id": three, "url": "https://c.test/three", "title": "Three" },
                ]},
            ],
        }),
    );
    assert_eq!(held.get("windows").and_then(Value::as_u64), Some(2), "{held}");
    assert_eq!(held.get("held").and_then(Value::as_u64), Some(3), "{held}");

    let answer = call(&mut verbs, json!({ "verb": "/session" }));
    let windows = answer.get("windows").and_then(Value::as_array).expect("windows");
    assert_eq!(windows.len(), 2, "{answer}");
    assert_eq!(windows[0]["instance"], json!(0));
    assert_eq!(windows[0]["console"], json!(true));
    assert_eq!(windows[0]["tabs"][0]["id"], json!(one));
    assert_eq!(windows[0]["tabs"][1]["id"], json!(two));
    assert_eq!(windows[1]["instance"], json!(2));
    assert_eq!(windows[1]["console"], json!(false));
    assert_eq!(windows[1]["tabs"][0]["id"], json!(three));
    // The flat list stays: every page in window order.
    assert_eq!(session_ids(&mut verbs), vec![one, two, three]);
}
