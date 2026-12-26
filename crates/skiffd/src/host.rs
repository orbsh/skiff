//! The extension host: one resident or on-demand guest per `extensions { }` declaration, over the
//! induction protocol crates. The wire vocabulary, session I/O and the PDEATHSIG spawn are
//! `induction-host`'s; skiff supplies what a host owns — the event-log cursor per session and the
//! effect surface (`host:invoke` routed to the same verb dispatcher).
//!
//! Scope today: spawn + `initialize`/`hello` handshake, event fan-out from the session's own cursor,
//! idle reap for non-resident guests, `host:invoke`, and the synchronous `before_navigate` gate
//! (200 ms budget, fail-open). The session polls the event log every 100 ms instead of waking on a
//! daemon broadcast: one dispatcher exists across both carriers, and a cursor poll is the same
//! cursor rule the library documents.
//!
//! Hang discipline mirrors the store-lock blood lesson: the std `Mutex<Verbs>` is locked only for a
//! verb dispatch or a short log read and released before any pipe await. A timed-out pipe write
//! ends the session rather than blocking the host.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use induction_host::{HostOps, InvokeCall, OpsFuture, Process, Routed, Spec, route_line, spawn};
use induction_protocol::{CallFrame, GuestFrame, parse_guest_line};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::verbs::Verbs;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const RESPAWN_DELAY: Duration = Duration::from_secs(10);
const EVENT_BATCH: usize = 256;
const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(60);
const HOT_ID_BASE: u64 = 1 << 62;
const HOT_DEADLINE: Duration = Duration::from_millis(200);
/// HTTP notification carrier (`url` + `on`): a small bounded queue and a fire-and-forget POST per
/// event row; an endpoint that fails this many times in a row is disabled with one log line.
const HTTP_QUEUE: usize = 64;
const HTTP_POLL: Duration = Duration::from_millis(100);
const HTTP_TIMEOUT: Duration = Duration::from_secs(1);
const HTTP_MAX_FAILURES: u32 = 5;
const HOT_QUEUE: usize = 4;
const EVENT_POLL: Duration = Duration::from_millis(100);

/// The intercept event name (docs/EXTENSIONS.md §4).
pub const BEFORE_NAVIGATE: &str = "skiff:before_navigate";
/// The ask event: a page asks a declared guest for this site's credentials (docs/EXTENSIONS.md §3).
pub const FILL_PASSWORD: &str = "skiff:fill_password";
/// The ask budget: a password manager may need to unlock or query a local database; unlike a
/// navigation verdict there is nothing to lose by waiting (wrong credentials are worse than none).
const ASK_BUDGET: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    Deny,
    Redirect(String),
}

/// Decode one `result` payload into a verdict. Anything unrecognised is `Allow`: the failure value
/// and the fail-open policy are the same outcome.
pub fn parse_verdict(result: &Value) -> Verdict {
    match result.get("verdict").and_then(Value::as_str) {
        Some("deny") => Verdict::Deny,
        Some("redirect") => match result.get("url").and_then(Value::as_str) {
            Some(u) if !u.is_empty() => Verdict::Redirect(u.to_string()),
            _ => Verdict::Allow,
        },
        _ => Verdict::Allow,
    }
}

/// What `answer_for` produced: a value already in hand, or a receiver to await.
enum Answer {
    Ready(Value),
    Pending(oneshot::Receiver<Value>),
}

pub struct HotCall {
    pub frame: CallFrame,
    pub reply: oneshot::Sender<Value>,
}

#[derive(Clone)]
pub struct Handle {
    pub name: String,
    pub events: Vec<String>,
    tx: mpsc::Sender<HotCall>,
}

impl Handle {
    pub fn new(name: impl Into<String>, events: Vec<String>, tx: mpsc::Sender<HotCall>) -> Self {
        Self {
            name: name.into(),
            events,
            tx,
        }
    }

    fn declares(&self, event: &str) -> bool {
        self.events.iter().any(|e| e == event)
    }
}

/// One `extensions` entry: a stdio guest to run (`cmd`) or a loopback HTTP endpoint to notify
/// (`url` + `on`), plus how long to keep a guest alive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decl {
    pub name: String,
    pub cmd: String,
    pub resident: bool,
    pub idle_ttl: Option<Duration>,
    pub base: Option<PathBuf>,
    /// HTTP notification carrier: POST each event row in `on` to this loopback URL. Answers are
    /// never read; the source schema cannot be asked of a plain endpoint, so `on` lives with the
    /// declaration.
    pub url: Option<String>,
    pub on: Vec<String>,
    /// Shared rule condition (domain half is evaluated here; the content half needs page DOM and
    /// belongs to the page-side consumer).
    pub condition: crate::rules::MatchRule,
}

impl Decl {
    pub fn new(name: impl Into<String>, cmd: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cmd: cmd.into(),
            resident: false,
            idle_ttl: None,
            base: None,
            url: None,
            on: Vec::new(),
            condition: crate::rules::MatchRule::default(),
        }
    }

    /// A stored extension-hook row -> a host declaration. Disabled rows are skipped.
    pub fn from_extension(e: &skiff_store::Extension) -> Option<Self> {
        if e.enabled == 0 {
            return None;
        }
        let condition = crate::rules::MatchRule::parse(&e.condition).unwrap_or_default();
        if !e.url.is_empty() {
            let on =
                e.on.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            return Some(Self {
                name: e.name.clone(),
                cmd: String::new(),
                resident: false,
                idle_ttl: None,
                base: None,
                url: Some(e.url.clone()),
                on,
                condition,
            });
        }
        if e.cmd.trim().is_empty() {
            return None;
        }
        Some(Self {
            name: e.name.clone(),
            cmd: e.cmd.clone(),
            resident: e.resident != 0,
            idle_ttl: Some(Duration::from_secs(e.idle_ttl)),
            base: None,
            url: None,
            on: Vec::new(),
            condition,
        })
    }

    /// The daemon-side half of the shared rule: deliver only when an event's URL passes the
    /// domain condition. An event with no URL cannot be judged and fails open (delivered).
    fn condition_allows_args(&self, args: &str) -> bool {
        let domain = self.condition.domain.trim();
        if domain.is_empty() || domain == "*" {
            return true;
        }
        let Ok(value) = serde_json::from_str::<Value>(args) else {
            return true;
        };
        let url = value.get("url").and_then(Value::as_str).or_else(|| {
            value
                .get("snapshot")
                .and_then(|s| s.get("url"))
                .and_then(Value::as_str)
        });
        match url {
            Some(url) => self.condition.matches_url(url),
            None => true,
        }
    }

    fn ttl(&self) -> Option<Duration> {
        if self.resident {
            return None;
        }
        match self.idle_ttl {
            Some(d) if d.is_zero() => None,
            Some(d) => Some(d),
            None => Some(DEFAULT_IDLE_TTL),
        }
    }

    /// `~/…` against HOME, an absolute path as written, a relative path against the declaring
    /// config file's directory.
    pub fn exec(&self) -> PathBuf {
        if let Some(rest) = self.cmd.strip_prefix("~/") {
            return match std::env::var_os("HOME") {
                Some(home) => PathBuf::from(home).join(rest),
                None => PathBuf::from(&self.cmd),
            };
        }
        let path = Path::new(&self.cmd);
        if path.is_absolute() {
            return path.to_path_buf();
        }
        match &self.base {
            Some(base) => base.join(path),
            None => path.to_path_buf(),
        }
    }
}

#[derive(Default)]
pub struct Registry {
    sessions: Mutex<Vec<Handle>>,
    decls: Mutex<Vec<Decl>>,
    spawning: Mutex<std::collections::HashSet<String>>,
    next_id: AtomicU64,
    /// Event row ids a caller is waiting on for an ask answer; a result frame whose id is neither
    /// a pending Hot call nor here is dropped (the guest answered something nobody asked for).
    answers: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    /// Answers that arrived before the waiter registered (the row id comes from the store write,
    /// so a fast guest can answer between that write and `answer_for`).
    late: Mutex<HashMap<u64, Value>>,
}

impl Registry {
    pub fn register(&self, h: Handle) {
        let mut v = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        v.retain(|s| s.name != h.name);
        v.push(h);
    }

    pub fn unregister(&self, name: &str) {
        let mut v = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        v.retain(|s| s.name != name);
    }

    fn declaring(&self, event: &str) -> Vec<Handle> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|s| s.declares(event))
            .cloned()
            .collect()
    }

    pub fn set_decls(&self, decls: Vec<Decl>) {
        *self
            .decls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = decls;
    }

    fn decl(&self, name: &str) -> Option<Decl> {
        self.decls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|d| d.name == name)
            .cloned()
    }

    fn decls(&self) -> Vec<Decl> {
        self.decls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Declarations that are not resident: the candidates an ask must cold-start when nobody live
    /// declares its event yet (their schema is only known after the handshake).
    fn non_resident(&self) -> Vec<Decl> {
        self.decls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|d| !d.resident)
            .cloned()
            .collect()
    }

    /// Where the answer to event row `id` lands. A value that arrived before this call is handed
    /// straight back — the waiter registers only after the store assigned the id.
    fn answer_for(&self, id: u64) -> Answer {
        if let Some(v) = self
            .late
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id)
        {
            return Answer::Ready(v);
        }
        let (tx, rx) = oneshot::channel();
        self.answers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, tx);
        Answer::Pending(rx)
    }

    /// Route one guest answer to its waiting ask. `false` = nobody asked yet; stash it briefly for
    /// a waiter that is a moment late.
    fn deliver(&self, id: u64, value: Value) -> bool {
        if let Some(tx) = self
            .answers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id)
        {
            let _ = tx.send(value);
            return true;
        }
        let mut late = self
            .late
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if id < HOT_ID_BASE {
            if late.len() >= 64 {
                late.clear();
            }
            late.insert(id, value);
        }
        false
    }

    fn is_spawning(&self, name: &str) -> bool {
        self.spawning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(name)
    }

    fn claim_spawn(&self, name: &str) -> bool {
        self.spawning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name.to_string())
    }

    fn release_spawn(&self, name: &str) {
        self.spawning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(name);
    }

    pub fn is_live(&self, name: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|s| s.name == name)
    }
}

/// The daemon's host handle: owns the registry, the verb surface borrowed by `host:invoke`, and the
/// tokio runtime the session tasks live on.
pub struct HostHandle {
    registry: Arc<Registry>,
    verbs: Arc<Mutex<Verbs>>,
    runtime: tokio::runtime::Runtime,
}

/// Spawn the resident sessions and HTTP pollers a declaration set asks for. Existing sessions are
/// left alone; a changed declaration ends its session on the next tick and is respawned with the
/// new one.
fn spawn_for_decls(
    host: &Arc<HostHandle>,
    decls: &[Decl],
    http_started: &mut std::collections::HashSet<String>,
    _initial: bool,
) {
    for d in decls {
        if d.resident && d.url.is_none() && !host.registry.is_live(&d.name) {
            let h = Arc::clone(host);
            let name = d.name.clone();
            host.runtime.spawn(async move {
                while let Some(current) = h.registry.decl(&name) {
                    if !current.resident || current.url.is_some() {
                        break;
                    }
                    if !h.registry.claim_spawn(&name) {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    session(Arc::clone(&h), current).await;
                    tokio::time::sleep(RESPAWN_DELAY).await;
                }
            });
        }
        if d.url.is_some() && http_started.insert(d.name.clone()) {
            let head = match host.verbs.lock() {
                Ok(v) => match v.host_event_head() {
                    Ok(head) => Some(head),
                    Err(e) => {
                        eprintln!(
                            "[host:{}] event head read failed: {e}; http route not started",
                            d.name
                        );
                        None
                    }
                },
                Err(e) => {
                    eprintln!(
                        "[host:{}] verb dispatcher poisoned: {e}; http route not started",
                        d.name
                    );
                    None
                }
            };
            if let Some(cursor) = head {
                let h = Arc::clone(host);
                let decl = d.clone();
                host.runtime.spawn(async move {
                    http_notifications(h, decl, cursor).await;
                });
            } else {
                http_started.remove(&d.name);
            }
        }
    }
}

impl HostHandle {
    /// Read the extension-hook rows (ns 18, the old config.kdl `extensions { }` block), start
    /// resident sessions and HTTP pollers, and keep the runtime alive for as long as the handle
    /// lives. A reload tick watches the store, so `/hook_set`/`/hook_delete` take effect without
    /// restarting the daemon.
    pub fn start(verbs: Arc<Mutex<Verbs>>) -> Result<Arc<Self>, String> {
        let rows = verbs
            .lock()
            .map_err(|e| format!("verb dispatcher poisoned: {e}"))?
            .extension_rows()?;
        let decls: Vec<Decl> = rows.iter().filter_map(Decl::from_extension).collect();
        let registry = Arc::new(Registry::default());
        registry.set_decls(decls.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| format!("host runtime: {e}"))?;
        let host = Arc::new(Self {
            registry,
            verbs,
            runtime,
        });
        let mut http_started: std::collections::HashSet<String> = std::collections::HashSet::new();
        spawn_for_decls(&host, &decls, &mut http_started, true);
        // Watch the store for console edits. Declarations are a handful of rows, so a 500 ms read
        // is cheap; unchanged rows are compared before any session is touched.
        let h = Arc::clone(&host);
        host.runtime.spawn(async move {
            let mut http_started = http_started;
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let rows = match h
                    .verbs
                    .lock()
                    .map_err(|e| format!("verb dispatcher poisoned: {e}"))
                    .and_then(|v| v.extension_rows())
                {
                    Ok(rows) => rows,
                    Err(_) => continue,
                };
                let decls: Vec<Decl> = rows.iter().filter_map(Decl::from_extension).collect();
                let old_decls = h.registry.decls();
                if decls == old_decls {
                    continue;
                }
                let old_names: std::collections::HashSet<String> =
                    old_decls.iter().map(|d| d.name.clone()).collect();
                let new_names: std::collections::HashSet<String> =
                    decls.iter().map(|d| d.name.clone()).collect();
                for gone in old_names.difference(&new_names) {
                    h.registry.unregister(gone);
                    http_started.remove(gone);
                }
                // A declaration whose url/on changed restarts its HTTP poller with a fresh cursor.
                for d in &decls {
                    if let Some(prev) = old_decls.iter().find(|p| p.name == d.name)
                        && prev != d
                    {
                        http_started.remove(&d.name);
                    }
                }
                h.registry.set_decls(decls.clone());
                spawn_for_decls(&h, &decls, &mut http_started, false);
            }
        });
        Ok(host)
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub fn decl_count(&self) -> usize {
        self.registry.decls().len()
    }

    pub fn is_live(&self, name: &str) -> bool {
        self.registry.is_live(name)
    }

    /// Make sure `name` has a live session (used for on-demand guests and `fill_password`).
    pub async fn ensure_async(host: &Arc<HostHandle>, name: &str) -> bool {
        ensure(host, name).await
    }

    /// `/fill_password {url, ctx?, user_hint?}`: cold-start candidate guests, write a
    /// `skiff:fill_password` event row, and wait up to 15 s for a declared guest's answer. The row
    /// id is the call id; failure is fail-closed (a wrong password is worse than none).
    pub fn fill_password(self: &Arc<Self>, req: &Value) -> Result<Value, String> {
        let url = req
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .ok_or("need url")?;
        let args = json!({
            "kind": FILL_PASSWORD,
            "url": url,
            "ctx": req.get("ctx").cloned().unwrap_or(Value::Null),
            "user_hint": req.get("user_hint").cloned().unwrap_or(Value::Null),
        });
        let host = Arc::clone(self);
        let (event_id, answer) = self
            .runtime
            .block_on(async move { ask(&host, FILL_PASSWORD, args, ASK_BUDGET).await })?;
        Ok(json!({ "event_id": event_id, "answer": answer }))
    }

    /// The synchronous gate for the CEF UI thread: asks every live session declaring
    /// `skiff:before_navigate` and fails open on any timeout or error. The outer 200 ms budget is
    /// the same constant the per-session waits use — a verdict that misses it does not land.
    pub fn before_navigate(&self, url: &str, ctx: &str) -> (Verdict, Option<String>) {
        let reg = Arc::clone(&self.registry);
        let url = url.to_string();
        let ctx = ctx.to_string();
        self.runtime.block_on(async move {
            match tokio::time::timeout(HOT_DEADLINE, before_navigate(&reg, &url, &ctx)).await {
                Ok(verdict) => verdict,
                Err(_) => {
                    eprintln!("[host] {BEFORE_NAVIGATE}: budget expired -> fail open");
                    (Verdict::Allow, None)
                }
            }
        })
    }
}

/// Fire one ask event and wait for the first answer from a session declaring `kind`.
///
/// The store's event row id IS the call id: a guest answers with a `result` frame carrying it, so
/// an event can return a value without a second protocol. Order is load-bearing — a session
/// snapshots its cursor at handshake, so the guest must be live BEFORE the row is written, or it
/// reads the row as history and never sees it.
async fn ask(
    host: &Arc<HostHandle>,
    kind: &str,
    args: Value,
    budget: Duration,
) -> Result<(u64, Value), String> {
    let mut askers = host.registry.declaring(kind);
    if askers.is_empty() {
        // The schema arrives with the hello, so with nothing live the only way to find who declares
        // this kind is to start the non-resident declarations; one that does not declare it reaps
        // itself after its idle window.
        for decl in host.registry.non_resident() {
            ensure(host, &decl.name).await;
        }
        askers = host.registry.declaring(kind);
    }
    if askers.is_empty() {
        return Err(format!("no extension declares {kind}"));
    }
    let id = {
        let mut verbs = host
            .verbs
            .lock()
            .map_err(|e| format!("verb dispatcher poisoned: {e}"))?;
        verbs
            .host_emit_event(kind, args.to_string(), now_ms())
            .map_err(|e| format!("emit {kind}: {e}"))?
    };
    match host.registry.answer_for(id) {
        Answer::Ready(v) => Ok((id, v)),
        Answer::Pending(rx) => match tokio::time::timeout(budget, rx).await {
            Ok(Ok(v)) => Ok((id, v)),
            Ok(Err(_)) => Err(format!("{kind}: the answer channel dropped")),
            Err(_) => Err(format!("{kind}: no answer within {}s", budget.as_secs())),
        },
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Drive `ensure` from synchronous callers.
pub fn ensure_blocking(host: &Arc<HostHandle>, name: &str) -> bool {
    host.runtime.block_on(ensure(host, name))
}

async fn ensure(host: &Arc<HostHandle>, name: &str) -> bool {
    if host.registry.is_live(name) {
        return true;
    }
    let Some(decl) = host.registry.decl(name) else {
        return false;
    };
    if host.registry.claim_spawn(name) {
        let h = Arc::clone(host);
        let spawned = decl.clone();
        host.runtime.spawn(async move { session(h, spawned).await });
    }
    for _ in 0..(HANDSHAKE_TIMEOUT.as_millis() / 20) as usize + 5 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if host.registry.is_live(name) {
            return true;
        }
        if !host.registry.is_spawning(name) {
            break;
        }
    }
    host.registry.is_live(name)
}

/// §4's intercept plane: ask every session declaring the event in registration order, take the
/// first non-`allow` verdict. Missing sessions, expired budgets, dropped channels and stalled queues
/// all fail open.
pub async fn before_navigate(reg: &Registry, url: &str, ctx: &str) -> (Verdict, Option<String>) {
    for h in reg.declaring(BEFORE_NAVIGATE) {
        let id = HOT_ID_BASE + reg.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = CallFrame::call(id, BEFORE_NAVIGATE, json!({ "url": url, "ctx": ctx }));
        let (tx, rx) = oneshot::channel();
        if h.tx.try_send(HotCall { frame, reply: tx }).is_err() {
            eprintln!(
                "[host:{}] {BEFORE_NAVIGATE}: queue full or session gone -> fail open",
                h.name
            );
            continue;
        }
        match tokio::time::timeout(HOT_DEADLINE, rx).await {
            Ok(Ok(result)) => match parse_verdict(&result) {
                Verdict::Allow => {}
                other => return (other, Some(h.name)),
            },
            Ok(Err(_)) => eprintln!("[host:{}] verdict channel dropped -> fail open", h.name),
            Err(_) => eprintln!("[host:{}] verdict budget expired -> fail open", h.name),
        }
    }
    (Verdict::Allow, None)
}

/// One log row as a `call` frame. `args` was stored as a JSON snapshot string; a corrupt one ships
/// as a raw string so the frame is never withheld by a decode miss.
pub fn event_row_frame(id: u64, kind: &str, args: &str, at: u64) -> CallFrame {
    let parsed: Value =
        serde_json::from_str(args).unwrap_or_else(|_| Value::String(args.to_string()));
    CallFrame::call(
        id,
        kind,
        json!({ "event_id": id, "at": at, "snapshot": parsed }),
    )
}

struct VerbOps<'a> {
    verbs: &'a Arc<Mutex<Verbs>>,
}

impl HostOps for VerbOps<'_> {
    /// `ctx.emit` → one event row in the store log (ns 8): the event name is the row's `kind`, the
    /// data value its `args` snapshot — so every subscriber sees it like any other event (a stdio
    /// session polling `/events`, an HTTP endpoint, the WS stream). `emit` carries no reply by
    /// contract: a refusal lands in the host log instead of in the guest.
    fn emit(&self, event: &str, data: &Value) -> Result<(), String> {
        let kind = event.trim();
        if kind.is_empty() {
            return Err("emit: empty event name".to_string());
        }
        if kind.starts_with("__") {
            return Err(format!("emit: reserved event name {kind:?}"));
        }
        let args = data.to_string();
        if args.len() > 1 << 20 {
            return Err(format!(
                "emit {kind}: payload {} bytes exceeds 1 MiB",
                args.len()
            ));
        }
        let mut verbs = self
            .verbs
            .lock()
            .map_err(|e| format!("verb dispatcher poisoned: {e}"))?;
        verbs
            .host_emit_event(kind, args, now_ms())
            .map(|_| ())
            .map_err(|e| format!("emit {kind}: {e}"))
    }

    fn invoke<'a>(&'a self, call: &'a InvokeCall) -> OpsFuture<'a> {
        let verbs = Arc::clone(self.verbs);
        Box::pin(async move {
            match call {
                InvokeCall::Verb { verb, args } => {
                    let mut object = match args {
                        Value::Object(m) => m.clone(),
                        Value::Null => serde_json::Map::new(),
                        _ => {
                            return Err(format!(
                                "invoke {verb}: args must be an object or null, got {args}"
                            ));
                        }
                    };
                    object.insert("verb".to_string(), Value::String(verb.clone()));
                    let request = Value::Object(object).to_string();
                    let answer = verbs
                        .lock()
                        .map_err(|e| format!("verb dispatcher poisoned: {e}"))?
                        .dispatch(&request);
                    let value: Value = serde_json::from_str(&answer)
                        .map_err(|e| format!("invoke {verb}: bad answer {answer:?}: {e}"))?;
                    if value.get("ok") == Some(&Value::Bool(false)) {
                        let err = value
                            .get("err")
                            .and_then(Value::as_str)
                            .unwrap_or("verb refused")
                            .to_string();
                        Err(err)
                    } else {
                        Ok(value)
                    }
                }
                InvokeCall::Booth { .. } => Err(
                    "skiff hosts no booths: the invoke arm's flat `verb` shape is the one this host serves"
                        .to_string(),
                ),
            }
        })
    }
}

/// The HTTP notification carrier (ADR-0004 Decision 2): an endpoint declared with `url` and `on`
/// receives every event row whose kind it lists as `POST {"event","event_id","at","args"}`. Answers
/// are never read; a full queue drops the event; five consecutive failures disable the endpoint.
///
/// The cursor starts at the log head at host start, so a restart does not replay history (same rule
/// as a stdio session). Polling every 100 ms matches the session's event loop and keeps all fan-out
/// on one read path (`host_events_since`) rather than adding a broadcast channel.
async fn http_notifications(host: Arc<HostHandle>, decl: Decl, mut cursor: u64) {
    let name = decl.name.clone();
    let Some(url) = decl.url.clone() else { return };
    if decl.on.is_empty() {
        eprintln!("[host:{name}] http {url}: needs `on \"<event>\" …`; not started");
        return;
    }
    let Some(target) = parse_http_url(&url) else {
        eprintln!(
            "[host:{name}] http {url}: only a loopback http://127.0.0.1:port/… or http://localhost:port/… endpoint is supported"
        );
        return;
    };
    let (tx, rx) = std::sync::mpsc::sync_channel::<String>(HTTP_QUEUE);
    let enabled = Arc::new(AtomicBool::new(true));
    let worker_enabled = Arc::clone(&enabled);
    let worker_name = name.clone();
    let worker_url = url.clone();
    std::thread::spawn(move || {
        http_worker(worker_name, worker_url, target, rx, worker_enabled);
    });
    eprintln!("[host:{name}] http ready (on: {:?}, url: {url})", decl.on);
    let mut ticker = tokio::time::interval(HTTP_POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        if !enabled.load(Ordering::Relaxed) {
            break;
        }
        // The declaration can change or disappear in the store; the reload tick restarts a poller
        // with a fresh cursor when it comes back.
        let current = host.registry.decl(&name);
        if current
            .as_ref()
            .map(|d| d.url != decl.url || d.on != decl.on)
            .unwrap_or(true)
        {
            break;
        }
        let rows = match host
            .verbs
            .lock()
            .map_err(|e| format!("verb dispatcher poisoned: {e}"))
            .and_then(|v| v.host_events_since(cursor, EVENT_BATCH))
        {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("[host:{name}] event poll failed: {e}");
                continue;
            }
        };
        for (id, kind, args, at) in rows {
            cursor = id;
            if !decl.on.iter().any(|e| e == &kind) {
                continue;
            }
            if !decl.condition_allows_args(&args) {
                continue;
            }
            let snapshot = serde_json::from_str::<Value>(&args).unwrap_or(Value::String(args));
            let body = json!({
                "event": kind,
                "event_id": id,
                "at": at,
                "args": snapshot,
            })
            .to_string();
            if tx.try_send(body).is_err() {
                eprintln!("[host:{name}] http queue full; dropped {kind} {id}");
            }
        }
    }
}

struct HttpTarget {
    host: String,
    port: u16,
    authority: String,
    path: String,
}

/// Parse a loopback `http://` endpoint. TLS is out of scope: a notification carrier is a
/// local-machine hook (the same trust boundary as the daemon's own 127.0.0.1 listener).
fn parse_http_url(url: &str) -> Option<HttpTarget> {
    let rest = url.strip_prefix("http://")?;
    let (hostport, path) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = if let Some(after) = hostport.strip_prefix('[') {
        let (h, rest) = after.split_once(']')?;
        let port = match rest.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None => 80,
        };
        (h.to_string(), port)
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        (h.to_string(), p.parse::<u16>().ok()?)
    } else {
        (hostport.to_string(), 80)
    };
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return None;
    }
    if host.is_empty() || hostport.contains('@') {
        return None;
    }
    Some(HttpTarget {
        host,
        port,
        authority: hostport.to_string(),
        path,
    })
}

fn http_worker(
    name: String,
    url: String,
    target: HttpTarget,
    rx: std::sync::mpsc::Receiver<String>,
    enabled: Arc<AtomicBool>,
) {
    let mut failures: u32 = 0;
    while let Ok(body) = rx.recv() {
        if post_notification(&target, &body) {
            failures = 0;
            continue;
        }
        failures += 1;
        if failures >= HTTP_MAX_FAILURES {
            eprintln!("[host:{name}] http {url} failed {failures} times; disabled");
            enabled.store(false, Ordering::Relaxed);
            break;
        }
    }
}

/// One bounded fire-and-forget POST. Only the status line is read: the answer is never used.
fn post_notification(target: &HttpTarget, body: &str) -> bool {
    let Ok(addrs) = (target.host.as_str(), target.port).to_socket_addrs() else {
        return false;
    };
    let mut stream = None;
    for addr in addrs {
        if let Ok(s) = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT) {
            stream = Some(s);
            break;
        }
    }
    let Some(mut stream) = stream else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
    let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        target.path,
        target.authority,
        body.len()
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    // Half-close so a simple server that reads to EOF can answer; HTTP servers that read by
    // Content-Length are unaffected by the FIN on the request side.
    let _ = stream.shutdown(Shutdown::Write);
    let mut buf = [0u8; 256];
    let n = stream.read(&mut buf).unwrap_or(0);
    let line = String::from_utf8_lossy(&buf[..n]);
    let status: u16 = line
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (200..300).contains(&status)
}

/// One session: spawn, handshake, then select over the event-log poll, host-initiated calls and the
/// child's stdout. Ends on child death, idle window, or a failed write; always unregisters.
pub async fn session(host: Arc<HostHandle>, decl: Decl) {
    let name = decl.name.clone();
    let spec = Spec::executable(&name, decl.exec().to_string_lossy().to_string());
    let mut process: Process = match spawn(&spec) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[host:{name}] spawn failed: {e}");
            host.registry.release_spawn(&name);
            return;
        }
    };
    let Some(hello) = process.link.handshake(HANDSHAKE_TIMEOUT).await else {
        eprintln!("[host:{name}] handshake failed (no/undecodable hello within budget)");
        process.kill();
        host.registry.release_spawn(&name);
        return;
    };
    if hello.name != name {
        eprintln!("[host:{name}] hello name mismatch: {:?}", hello.name);
    }
    let declares_hot = hello.schema.receives(BEFORE_NAVIGATE);
    let ttl = if declares_hot { None } else { decl.ttl() };
    eprintln!(
        "[host:{name}] ready (on: {:?}, retention: {})",
        hello.schema.on(),
        match ttl {
            Some(t) => format!("{}s idle", t.as_secs()),
            None if declares_hot => "resident (Hot face)".to_string(),
            None => "resident".to_string(),
        }
    );

    let (hot_tx, mut hot_rx) = mpsc::channel::<HotCall>(HOT_QUEUE);
    host.registry.register(Handle {
        name: name.clone(),
        events: hello.schema.on(),
        tx: hot_tx,
    });
    host.registry.release_spawn(&name);

    let mut cursor = match host
        .verbs
        .lock()
        .map_err(|e| format!("verb dispatcher poisoned: {e}"))
        .and_then(|v| v.host_event_head())
    {
        Ok(head) => head,
        Err(e) => {
            eprintln!("[host:{name}] event head read failed: {e}; session ends");
            host.registry.unregister(&name);
            process.kill();
            return;
        }
    };
    let mut pending: HashMap<u64, oneshot::Sender<Value>> = HashMap::new();
    let mut last = tokio::time::Instant::now();
    let induction_host::Link { reader, writer } = &mut process.link;
    let mut ticker = tokio::time::interval(EVENT_POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    'outer: loop {
        tokio::select! {
            _ = ticker.tick() => {
                // A declaration removed, disabled, or changed (cmd/ttl/residency) ends this
                // session; the host's reload tick will spawn a fresh one if it still exists.
                let current = host.registry.decl(&name);
                if current
                    .as_ref()
                    .map(|d| {
                        d.cmd != decl.cmd
                            || d.resident != decl.resident
                            || d.idle_ttl != decl.idle_ttl
                            || d.url != decl.url
                    })
                    .unwrap_or(true)
                {
                    eprintln!("[host:{name}] declaration changed or removed; ending session");
                    break 'outer;
                }
                let rows = match host.verbs.lock() {
                    Ok(v) => v.host_events_since(cursor, EVENT_BATCH),
                    Err(e) => Err(format!("verb dispatcher poisoned: {e}")),
                };
                let rows = match rows {
                    Ok(rows) => rows,
                    Err(e) => {
                        eprintln!("[host:{name}] event read failed: {e}; ending session");
                        break 'outer;
                    }
                };
                for (id, kind, args, at) in rows {
                    if !hello.schema.receives(&kind) {
                        cursor = id;
                        continue;
                    }
                    if !decl.condition_allows_args(&args) {
                        cursor = id;
                        continue;
                    }
                    let frame = event_row_frame(id, &kind, &args, at);
                    if !writer.write_line(&frame.to_line(), WRITE_TIMEOUT).await {
                        eprintln!("[host:{name}] write failed at event {id}; ending session");
                        break 'outer;
                    }
                    cursor = id;
                    last = tokio::time::Instant::now();
                }
                if let Some(ttl) = ttl
                    && last.elapsed() >= ttl
                {
                    eprintln!("[host:{name}] idled out after {}s", ttl.as_secs());
                    break 'outer;
                }
            }
            hot = hot_rx.recv() => {
                let Some(hot) = hot else { break 'outer };
                let id = hot.frame.id;
                pending.insert(id, hot.reply);
                if !writer.write_line(&hot.frame.to_line(), WRITE_TIMEOUT).await {
                    pending.remove(&id);
                    eprintln!("[host:{name}] hot write failed; ending session");
                    break 'outer;
                }
                last = tokio::time::Instant::now();
            }
            line = reader.next_frame() => {
                let Some(line) = line else { break 'outer };
                if let Some(GuestFrame::Result(r)) = parse_guest_line(&line)
                    && let Some(id) = r.id.as_u64() {
                        if let Some(tx) = pending.remove(&id) {
                            let _ = tx.send(r.result);
                            continue;
                        }
                        if host.registry.deliver(id, r.result) {
                            continue;
                        }
                    }
                match route_line(&VerbOps { verbs: &host.verbs }, &line).await {
                    Routed::Reply(reply) => {
                        if !writer.write_line(&reply.to_line(), WRITE_TIMEOUT).await {
                            eprintln!("[host:{name}] reply write failed");
                            break 'outer;
                        }
                        last = tokio::time::Instant::now();
                    }
                    Routed::Accepted | Routed::Result(_) => {}
                    Routed::DecodeFailed => {
                        eprintln!("[host:{name}] undecodable frame: {line}");
                    }
                }
            }
        }
    }
    host.registry.unregister(&name);
    process.kill();
}
