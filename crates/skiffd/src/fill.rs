//! `/fill_password {url, ctx?, user_hint?}` — the ask face of the extension host (docs/EXTENSIONS.md §3).
//!
//! Like `/exec_js` and `/before_navigate`, this is intercepted before the `Verbs` lock on both
//! carriers: the host waits up to 15 s for a guest's answer, and that guest (or a page during the
//! same moment) may call back into the daemon through `host:invoke`. Holding the store lock across
//! an ask would deadlock that callback. The answer is fail-closed: no host, no declaring guest,
//! timeout, or a malformed answer are errors, never an empty credential.

use std::sync::Arc;

use serde_json::{json, Value};

/// A synchronous ask carrier installed by the daemon when the extension host is running.
pub type FillPassword = Arc<dyn Fn(&Value) -> String + Send + Sync>;

/// Is this request `/fill_password`? Parsed once so the carrier can route it before taking the lock.
pub fn is_request(request: &str) -> bool {
    serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|value| {
            value
                .get("verb")
                .and_then(Value::as_str)
                .map(|verb| verb == "/fill_password")
        })
        .unwrap_or(false)
}

/// Answer a `/fill_password` request without touching `Verbs`; `None` means another verb.
pub fn answer(request: &str, fill: Option<&FillPassword>) -> Option<String> {
    let value: Value = serde_json::from_str(request).ok()?;
    if value.get("verb").and_then(Value::as_str) != Some("/fill_password") {
        return None;
    }
    let url = value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty());
    if url.is_none() {
        return Some(json!({ "ok": false, "err": "need url" }).to_string());
    }
    let out = match fill {
        None => json!({
            "ok": false,
            "err": "no extension host: start the daemon with the host enabled (Unix)",
        }),
        Some(fill) => {
            let reply = fill(&value);
            match serde_json::from_str::<Value>(&reply) {
                // The host answers `{event_id, answer}` on every completed ask; the guest's own
                // `answer.ok` decides whether the vault found a credential. A host-level refusal
                // arrives as `{ok:false, err}`.
                Ok(host_answer)
                    if host_answer.get("ok").and_then(Value::as_bool) == Some(false) =>
                {
                    json!({
                        "ok": false,
                        "err": host_answer.get("err").and_then(Value::as_str).unwrap_or("fill_password failed"),
                    })
                }
                Ok(host_answer) if host_answer.get("answer").is_some() => json!({
                    "ok": true,
                    "event_id": host_answer.get("event_id").cloned().unwrap_or(Value::Null),
                    "answer": host_answer["answer"],
                }),
                Ok(answer) => answer,
                Err(e) => json!({
                    "ok": false,
                    "err": format!("extension host answered {reply:?}: {e}"),
                }),
            }
        }
    };
    Some(out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_url_and_non_fill_are_handled() {
        assert!(is_request(r#"{"verb":"/fill_password","url":"https://example.org"}"#));
        assert!(!is_request(r#"{"verb":"/open","url":"https://example.org"}"#));
        assert!(answer(r#"{"verb":"/open"}"#, None).is_none());
        let missing = answer(r#"{"verb":"/fill_password"}"#, None).expect("answer");
        assert!(missing.contains("need url"), "{missing}");
        let no_host = answer(r#"{"verb":"/fill_password","url":"https://example.org"}"#, None)
            .expect("answer");
        assert!(no_host.contains("\"ok\":false"), "{no_host}");
    }

    #[test]
    fn forwards_url_and_passes_through_the_guest_answer() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = Arc::clone(&seen);
        let fill: FillPassword = Arc::new(move |req| {
            captured
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(req.clone());
            json!({"event_id": 7, "answer": {"ok": true, "user": "me", "password": "s3cret"}})
                .to_string()
        });
        let text = answer(
            r#"{"verb":"/fill_password","url":"https://example.org","user_hint":"me"}"#,
            Some(&fill),
        )
        .expect("answer");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["ok"], json!(true), "{value}");
        assert_eq!(value["answer"]["password"], json!("s3cret"), "{value}");
        assert_eq!(
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[0]["user_hint"],
            json!("me")
        );
    }
}
