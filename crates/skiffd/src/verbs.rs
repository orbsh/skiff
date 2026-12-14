//! The verbs: one dispatcher, more than one carrier.
//!
//! `{"verb": "…"}` in, `{"ok": …}` out. The unix socket carries that as one line in, one line out
//! (`skiff` the CLI); CEF's process messages carry the same string for the console (`skiff://panel/`).
//! Both end here on purpose: a verb must behave the same whoever asks, and a second dispatch table
//! would be a second set of bugs.
//!
//! The answer shape is the contract. `ok:false` carries `err` as plain text, which both carriers pass
//! through unchanged — the CLI prints it, the console shows it.

use serde_json::{json, Value};
use skiff_store::SkiffStore;

/// Dispatch one request. Never fails as a transport: a malformed request is an answer too.
pub fn dispatch(store: &SkiffStore, request: &str) -> String {
    let answer = match serde_json::from_str::<Value>(request) {
        Ok(req) => answer_for(store, &req),
        Err(e) => json!({ "ok": false, "err": format!("bad request: {e}") }),
    };
    answer.to_string()
}

fn answer_for(store: &SkiffStore, req: &Value) -> Value {
    let verb = req.get("verb").and_then(Value::as_str).unwrap_or("");
    match verb {
        "status" => answer_or(store, status),
        "pages" => {
            let limit = req.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            answer_or(store, |store| pages(store, limit))
        }
        other => json!({ "ok": false, "err": format!("unknown verb {other:?}") }),
    }
}

fn answer_or(
    store: &SkiffStore,
    verb: impl Fn(&SkiffStore) -> Result<Value, String>,
) -> Value {
    match verb(store) {
        Ok(answer) => answer,
        Err(e) => json!({ "ok": false, "err": e }),
    }
}

fn status(store: &SkiffStore) -> Result<Value, String> {
    let epoch = store.epoch().map_err(|e| e.to_string())?;
    let live = store.live_pages().map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "epoch": epoch,
        "open_pages": live.len(),
        "ctx": ctx_name(store)?,
    }))
}

fn pages(store: &SkiffStore, limit: usize) -> Result<Value, String> {
    let live = store.live_pages().map_err(|e| e.to_string())?;
    let rows: Vec<Value> = live
        .iter()
        .take(limit)
        .map(|(k, p)| json!({ "id": k.id, "title": p.title, "url": p.url }))
        .collect();
    Ok(json!({ "ok": true, "pages": rows }))
}

/// The current context's name. An empty slot is the initial state, and the initial state has a name.
pub fn ctx_name(store: &SkiffStore) -> Result<String, String> {
    let ctx = store.state_text(0).map_err(|e| e.to_string())?;
    Ok(if ctx.is_empty() { "inbox".to_string() } else { ctx })
}

