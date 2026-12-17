//! `/exec_js` — evaluating JavaScript in a live page on behalf of an external caller.
//!
//! The daemon owns the verb table but not a renderer: the code runs in the browser process, which
//! asks the page's own `__skiff_invoke` channel for the result. The daemon forwards the request over
//! the browser process's control socket (the same one `/open` reaches through the window inventory,
//! but this call needs an answer, so it is a direct request). Both external carriers — the unix
//! socket and the loopback HTTP listener — reach this through [`answer`], before the `Verbs` lock:
//! a synchronous JS evaluation may be slow, and a page evaluating code may itself call back into the
//! daemon through `__skiff_invoke`; taking the store lock for the duration would deadlock that.
//!
//! Failures are explicit: no browser process, no page, a thrown exception, an unserialisable value
//! and a timeout all answer `{"ok":false,"err":…}` rather than pretending the evaluation returned
//! nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

/// How long a browser process may take to answer `/exec_js` (the page wrapper has its own slightly
/// shorter wait; this one covers the socket round trip).
const EXEC_TIMEOUT: Duration = Duration::from_secs(12);

/// Upper bound on one code string; the HTTP listener's body cap is much larger, this keeps a runaway
/// caller from pinning a renderer with a megabyte of script.
const MAX_CODE: usize = 1024 * 1024;

/// The browser process's control socket sitting beside the daemon's own.
pub fn browser_socket(daemon_socket: &Path) -> PathBuf {
    daemon_socket.with_file_name("skiffd-window.sock")
}

/// A synchronous evaluator installed by the carrier. It takes `(code, page_id)` and returns the
/// already-shaped JSON answer (`{"ok":true,"result":…}` or `{"ok":false,"err":…}`).
pub type ExecJs = Arc<dyn Fn(&str, Option<u64>) -> Value + Send + Sync>;

/// The evaluator that talks to the browser process over its control socket.
pub fn closure(control: PathBuf) -> ExecJs {
    Arc::new(move |code: &str, page_id: Option<u64>| {
        let mut request = json!({ "verb": "/exec_js", "code": code });
        if let Some(id) = page_id {
            request["page_id"] = json!(id);
        }
        match call_browser(&control, &request, EXEC_TIMEOUT) {
            Ok(answer) if answer.get("ok").and_then(Value::as_bool) == Some(true) => answer,
            Ok(answer) => json!({
                "ok": false,
                "err": answer.get("err").and_then(Value::as_str).unwrap_or("exec_js failed"),
            }),
            Err(err) => json!({ "ok": false, "err": err }),
        }
    })
}

/// Is this request `/exec_js`? Parsed once so the carrier can route it before taking the store lock.
pub fn is_request(request: &str) -> bool {
    serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|value| {
            value
                .get("verb")
                .and_then(Value::as_str)
                .map(|verb| verb == "/exec_js")
        })
        .unwrap_or(false)
}

/// Answer an `/exec_js` request without touching `Verbs`; `None` means this is a different verb.
pub fn answer(request: &str, exec: Option<&ExecJs>) -> Option<String> {
    let value: Value = serde_json::from_str(request).ok()?;
    if value.get("verb").and_then(Value::as_str) != Some("/exec_js") {
        return None;
    }
    let code = match value.get("code").and_then(Value::as_str) {
        Some(code) if !code.trim().is_empty() => code,
        _ => return Some(json!({ "ok": false, "err": "/exec_js needs code" }).to_string()),
    };
    if code.len() > MAX_CODE {
        return Some(
            json!({ "ok": false, "err": format!("/exec_js code is too long (max {MAX_CODE} bytes)") })
                .to_string(),
        );
    }
    let page_id = value.get("page_id").and_then(Value::as_u64);
    let out = match exec {
        None => json!({
            "ok": false,
            "err": "no browser process: start one with `skiffd window`",
        }),
        Some(exec) => exec(code, page_id),
    };
    Some(out.to_string())
}

fn call_browser(control: &Path, request: &Value, timeout: Duration) -> Result<Value, String> {
    let mut stream = skiff_ipc::Stream::connect(control).map_err(|e| {
        format!(
            "no browser process is listening on {} ({e})",
            control.display()
        )
    })?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    skiff_ipc::write_line(&mut stream, &request.to_string()).map_err(|e| {
        format!(
            "the browser process on {} would not take the request: {e}",
            control.display()
        )
    })?;
    let line = skiff_ipc::read_one(&mut stream).map_err(|e| {
        format!(
            "the browser process on {} closed the connection without answering: {e}",
            control.display()
        )
    })?;
    serde_json::from_str(&line).map_err(|e| {
        format!(
            "the browser process on {} answered {line:?}, which is not JSON: {e}",
            control.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_code_and_non_exec_are_answered_without_a_browser() {
        assert!(is_request(r#"{"verb":"/exec_js","code":"1+1"}"#));
        assert!(!is_request(r#"{"verb":"/open","url":"https://example.org"}"#));
        assert!(answer(r#"{"verb":"/open"}"#, None).is_none());
        let missing = answer(r#"{"verb":"/exec_js"}"#, None).expect("exec answer");
        assert!(missing.contains("\"ok\":false"), "{missing}");
        let long = "x".repeat(MAX_CODE + 1);
        let request = json!({ "verb": "/exec_js", "code": long }).to_string();
        let answer = answer(&request, None).expect("exec answer");
        assert!(answer.contains("too long"), "{answer}");
    }

    #[test]
    fn evaluator_receives_code_and_optional_page_id() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = Arc::clone(&seen);
        let exec: ExecJs = Arc::new(move |code, page_id| {
            captured
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((code.to_string(), page_id));
            json!({ "ok": true, "result": 42 })
        });
        let answer = answer(
            r#"{"verb":"/exec_js","code":"6*7","page_id":9}"#,
            Some(&exec),
        )
        .expect("answer");
        assert_eq!(answer, r#"{"ok":true,"result":42}"#);
        assert_eq!(
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            &[("6*7".to_string(), Some(9))]
        );
    }
}
