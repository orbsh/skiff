//! The `/before_navigate` gate request, shared by the socket and the HTTP carrier.
//!
//! The browser process asks the daemon before a main-frame navigation; the daemon answers with the
//! first non-`allow` verdict from the extension host, or `allow` when no host/gate is installed.
//! The request must not touch the verb dispatcher's lock: a guest consulted by the gate may call a
//! verb back through `host:invoke`, and holding the lock across the 200 ms wait would deadlock it.

use std::sync::Arc;

use serde_json::{Value, json};

/// Answers one `/before_navigate` request in the same JSON-answer shape as the verb table. Built
/// once at daemon start around the extension host; `None` (no host, non-Unix builds) fails open.
pub type NavigateGate = Arc<dyn Fn(&str, &str) -> String + Send + Sync>;

/// Whether this request is the navigation gate (so a carrier can route it before the dispatcher
/// lock and, for the HTTP async runtime, off the runtime thread: the gate blocks up to 200 ms).
pub fn is_request(request: &str) -> bool {
    serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|v| v.get("verb").and_then(Value::as_str).map(|v| v == "/before_navigate"))
        .unwrap_or(false)
}

/// Intercept a `/before_navigate` request before the daemon locks `Verbs`. `None` means the
/// request is an ordinary verb and the normal dispatcher should handle it.
pub fn answer(request: &str, gate: Option<&NavigateGate>) -> Option<String> {
    let value: Value = serde_json::from_str(request).ok()?;
    if value.get("verb").and_then(Value::as_str)? != "/before_navigate" {
        return None;
    }
    let url = value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if url.is_empty() {
        return Some(json!({ "ok": false, "err": "/before_navigate needs a url" }).to_string());
    }
    let ctx = value.get("ctx").and_then(Value::as_str).unwrap_or("");
    Some(match gate {
        Some(gate) => gate(url, ctx),
        None => json!({ "ok": true, "verdict": "allow", "url": url }).to_string(),
    })
}
