//! The loopback HTTP/JSON listener (ADR-0004 Decision 1): one handler table, two carriers.
//!
//! `127.0.0.1:<port>` speaks the same verbs the unix socket does: `POST /<verb>` with a JSON body
//! becomes `{"verb": "/<verb>", ...body}` and is answered with the verb's JSON answer. `GET /config`
//! and `GET /status` are the read-only conveniences. `GET /events` with a WebSocket upgrade streams
//! new event rows (`{"type":"events","events":[...],"head":N}`) as they land in the store log; the
//! cursor starts at the log head unless `?since=N` asks for an earlier point.
//!
//! Loopback only, deliberately unauthenticated (the local machine is the boundary, same ruling as
//! the extension plane). The listener is never on the daemon's critical path: a bind failure is
//! reported and the socket carrier keeps working. Hand-rolled HTTP/1.1 — the request surface is a
//! handful of shapes (`POST`, `GET`, `OPTIONS`, `Connection: close`) and no header outside
//! Content-Length / Upgrade is read.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::gate::NavigateGate;
use crate::verbs::Verbs;

const MAX_HEADER: usize = 64 * 1024;
/// `/brief` accepts up to 16 MB of markdown; leave room for JSON escaping and other verbs.
const MAX_BODY: usize = 32 * 1024 * 1024;
const WS_POLL: Duration = Duration::from_millis(200);

/// Bind `127.0.0.1:port` and serve the verb table on a background thread. Returns the bound port
/// (useful when the caller passed 0). Binding happens on the caller's thread so an occupied port is
/// an immediate error the daemon can report and continue past.
pub fn spawn(
    port: u16,
    verbs: Arc<Mutex<Verbs>>,
    gate: Option<NavigateGate>,
    exec_js: Option<crate::exec::ExecJs>,
    fill_password: Option<crate::fill::FillPassword>,
) -> Result<u16, String> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("bind 127.0.0.1:{port}: {e}"))?;
    let bound = std_listener
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?
        .port();
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking: {e}"))?;
    std::thread::Builder::new()
        .name("skiffd-http".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("http: runtime: {e}");
                    return;
                }
            };
            runtime.block_on(async move {
                let listener = match TcpListener::from_std(std_listener) {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("http: listener: {e}");
                        return;
                    }
                };
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        continue;
                    };
                    let verbs = Arc::clone(&verbs);
                    let gate = gate.clone();
                    let exec_js = exec_js.clone();
                    let fill_password = fill_password.clone();
                    tokio::spawn(async move {
                        let _ = handle(stream, verbs, gate, exec_js, fill_password).await;
                    });
                }
            });
        })
        .map_err(|e| format!("spawn http thread: {e}"))?;
    Ok(bound)
}

/// The parsed request head: method, path (without query), query, lowercased headers, leftover body?
/// None — headers are read one byte at a time so the stream is positioned exactly after `\r\n\r\n`
/// (a WebSocket handshake must find its frames starting there).
struct Head {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

async fn read_head(stream: &mut TcpStream) -> Result<Option<Head>, String> {
    let mut bytes: Vec<u8> = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).await.map_err(|e| e.to_string())?;
        if n == 0 {
            if bytes.is_empty() {
                return Ok(None);
            }
            return Err("connection closed inside the header".to_string());
        }
        bytes.push(byte[0]);
        if bytes.len() > MAX_HEADER {
            return Err("header too large".to_string());
        }
        if bytes.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&bytes[..bytes.len() - 4]).into_owned();
    let mut lines = text.split("\r\n");
    let request = lines.next().unwrap_or("");
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    Ok(Some(Head {
        method,
        path,
        query,
        headers,
    }))
}

async fn handle(
    mut stream: TcpStream,
    verbs: Arc<Mutex<Verbs>>,
    gate: Option<NavigateGate>,
    exec_js: Option<crate::exec::ExecJs>,
    fill_password: Option<crate::fill::FillPassword>,
) -> Result<(), String> {
    let Some(head) = read_head(&mut stream).await? else {
        return Ok(());
    };
    if head.method == "OPTIONS" {
        return write_response(&mut stream, 204, "No Content", "", &[]).await;
    }
    // WebSocket upgrade for the event stream.
    if head.method == "GET"
        && head.path == "/events"
        && head
            .header("upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
    {
        return serve_events(stream, head, verbs).await;
    }
    let name = head.path.trim_start_matches('/');
    if name.is_empty() || name.contains('/') {
        return write_json(&mut stream, 404, &json!({ "ok": false, "err": "unknown path" })).await;
    }
    // Map the path to a verb: config is `/config`, status is the bare `status` verb, everything else
    // is `/<name>`.
    let verb = match name {
        "config" => "/config".to_string(),
        "status" => "status".to_string(),
        _ => format!("/{name}"),
    };
    let content_length: usize = head
        .header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY {
        return write_json(
            &mut stream,
            413,
            &json!({ "ok": false, "err": "request body too large" }),
        )
        .await;
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream
            .read_exact(&mut body)
            .await
            .map_err(|e| format!("read body: {e}"))?;
    }
    let request = if content_length == 0 {
        json!({ "verb": verb })
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(Value::Object(mut object)) => {
                object.insert("verb".to_string(), Value::String(verb));
                Value::Object(object)
            }
            Ok(other) => {
                return write_json(
                    &mut stream,
                    400,
                    &json!({ "ok": false, "err": format!("body must be a JSON object, got {other}") }),
                )
                .await;
            }
            Err(e) => {
                return write_json(
                    &mut stream,
                    400,
                    &json!({ "ok": false, "err": format!("invalid JSON: {e}") }),
                )
                .await;
            }
        }
    };
    let request_text = request.to_string();
    let answer = if crate::exec::is_request(&request_text) {
        // The browser round trip blocks while a page evaluates; keep it off the HTTP runtime thread.
        match exec_js {
            Some(exec) => {
                let request = request_text.clone();
                tokio::task::spawn_blocking(move || {
                    crate::exec::answer(&request, Some(&exec)).unwrap_or_default()
                })
                .await
                .unwrap_or_else(|e| {
                    json!({ "ok": false, "err": format!("exec_js task: {e}") }).to_string()
                })
            }
            None => crate::exec::answer(&request_text, None).unwrap_or_default(),
        }
    } else if crate::fill::is_request(&request_text) {
        // The ask can wait 15 s for a password manager; keep it off the HTTP runtime thread.
        match fill_password {
            Some(fill) => {
                let request = request_text.clone();
                tokio::task::spawn_blocking(move || {
                    crate::fill::answer(&request, Some(&fill)).unwrap_or_default()
                })
                .await
                .unwrap_or_else(|e| {
                    json!({ "ok": false, "err": format!("fill_password task: {e}") }).to_string()
                })
            }
            None => crate::fill::answer(&request_text, None).unwrap_or_default(),
        }
    } else if crate::gate::is_request(&request_text) {
        match gate {
            // The gate's sync runtime block would panic on the HTTP runtime thread; run it on a
            // blocking worker instead (the 200 ms budget stays the same).
            Some(gate) => {
                tokio::task::spawn_blocking(move || {
                    crate::gate::answer(&request_text, Some(&gate)).unwrap_or_default()
                })
                .await
                .unwrap_or_else(|e| json!({ "ok": false, "err": format!("gate task: {e}") }).to_string())
            }
            None => crate::gate::answer(&request_text, None).unwrap_or_default(),
        }
    } else {
        dispatch(&verbs, &request_text)
    };
    let value: Value = serde_json::from_str(&answer).unwrap_or_else(|_| json!({ "ok": true, "answer": answer }));
    write_json(&mut stream, 200, &value).await
}

fn dispatch(verbs: &Arc<Mutex<Verbs>>, request: &str) -> String {
    match verbs.lock() {
        Ok(mut v) => v.dispatch(request),
        Err(e) => json!({ "ok": false, "err": format!("verb dispatcher poisoned: {e}") }).to_string(),
    }
}

async fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> Result<(), String> {
    let text = value.to_string();
    write_response(stream, status, status_text(status), &text, &[("Content-Type", "application/json")])
        .await
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    }
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
    extra: &[(&str, &str)],
) -> Result<(), String> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: POST, GET, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if !body.is_empty() {
        stream
            .write_all(body.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
    }
    let _ = stream.shutdown().await;
    Ok(())
}

/// Complete the WebSocket handshake and stream new event rows until the client goes away.
async fn serve_events(
    mut stream: TcpStream,
    head: Head,
    verbs: Arc<Mutex<Verbs>>,
) -> Result<(), String> {
    let Some(key) = head.header("sec-websocket-key").map(str::to_string) else {
        return write_json(
            &mut stream,
            400,
            &json!({ "ok": false, "err": "missing Sec-WebSocket-Key" }),
        )
        .await;
    };
    let accept = derive_accept_key(key.as_bytes());
    let reply = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream
        .write_all(reply.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut ws = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;

    // The cursor: `?since=N` asks for a point in the log; otherwise start at the head (a fresh
    // subscriber does not replay history, same rule as the extension host).
    let mut cursor = match query_value(&head.query, "since").and_then(|v| v.parse::<u64>().ok()) {
        Some(since) => since,
        None => current_head(&verbs),
    };
    let mut ticker = tokio::time::interval(WS_POLL);
    loop {
        tokio::select! {
            incoming = ws.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if ws.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            _ = ticker.tick() => {
                let (rows, head_id) = poll_events(&verbs, cursor);
                if !rows.is_empty() {
                    if let Some(last) = rows.last().and_then(|r| r.get("id")).and_then(Value::as_u64) {
                        cursor = last;
                    }
                    let frame = json!({ "type": "events", "events": rows, "head": head_id });
                    if ws.send(Message::Text(frame.to_string().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
    let _ = ws.close(None).await;
    Ok(())
}

fn query_value(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v.to_string());
        }
    }
    None
}

fn current_head(verbs: &Arc<Mutex<Verbs>>) -> u64 {
    let answer = dispatch(verbs, r#"{"verb":"/events","tail":0}"#);
    serde_json::from_str::<Value>(&answer)
        .ok()
        .and_then(|v| v.get("head").and_then(Value::as_u64))
        .unwrap_or(0)
}

/// Fetch rows with id > `cursor`; the lock is taken only for the dispatch and released before the
/// caller sends. No await happens while the dispatcher is locked.
fn poll_events(verbs: &Arc<Mutex<Verbs>>, cursor: u64) -> (Vec<Value>, u64) {
    let request = json!({ "verb": "/events", "cursor": cursor, "limit": 256 }).to_string();
    let answer = dispatch(verbs, &request);
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return (Vec::new(), cursor);
    };
    let head = value.get("head").and_then(Value::as_u64).unwrap_or(cursor);
    let rows = value
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    (rows, head)
}
