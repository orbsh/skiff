//! skiffd — the process (docs/ADR-0002-one-process.md).
//!
//! It holds the store it was given (copied from mudra), the config it reads, and one socket every
//! other component talks to. The windows arrive with CEF; when they do, they are this process's
//! windows, not a service it spawns.
//!
//! `check` reads the store and the config and prints what it found — that is the migration check
//! from docs/MIGRATION.md, not a debugging helper: the copied store either opens or the copy is
//! wrong.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use skiffd::config;
use skiffd::os::platform;

/// The default layer, inside the binary. A daemon whose config depends on where its executable sits
/// is a daemon that breaks the first time it is moved (or run through a symlink, or from a store
/// path), so the shipped defaults are compiled in and only the user's two layers are read from disk.
const DEFAULT_CONFIG: &str = include_str!("../../../config.kdl");

#[derive(Parser)]
#[command(name = "skiffd", about = "skiff's process: store, verbs, windows")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Boot CEF and enter its message loop (no window — proves the renderer starts inside skiffd)
    #[cfg(feature = "window")]
    Cef,
    /// Open one window on a URL; frameless, X11 handle handed to CEF under XWayland
    #[cfg(feature = "window")]
    Window {
        /// Defaults to about:blank
        url: Option<String>,
    },
    /// Read the store and the config, and report what is in them (the migration check)
    Check,
    /// Serve the verb socket
    Run {
        /// Socket path; overrides `daemon { socket … }` and the default under $XDG_RUNTIME_DIR
        #[arg(long)]
        socket: Option<PathBuf>,
    },
}

fn main() -> std::process::ExitCode {
    // CEF re-executes this binary for each of its child processes (renderer, GPU, utility). Those
    // children must leave here, before the daemon touches a store or a socket, and return CEF's own
    // exit code.
    #[cfg(feature = "window")]
    if let Some(code) = skiff_window::execute() {
        return std::process::ExitCode::from(code as u8);
    }
    let cli = Cli::parse();
    let out = match cli.cmd {
        Cmd::Check => check(),
        Cmd::Run { socket } => run(socket.as_deref()),
        #[cfg(feature = "window")]
        Cmd::Cef => cef(),
        #[cfg(feature = "window")]
        Cmd::Window { url } => window(url.as_deref().unwrap_or("about:blank")),
    };
    match out {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skiffd: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "window")]
fn cef() -> Result<(), String> {
    let cache = data_dir()?.join("cef-cache");
    println!("booting CEF, cache {}", cache.display());
    skiff_window::boot(&cache)
}

#[cfg(feature = "window")]
fn window(url: &str) -> Result<(), String> {
    let cache = data_dir()?.join("cef-cache");
    skiff_window::run(&cache, url)
}

fn data_dir() -> Result<PathBuf, String> {
    platform().data_dir()
}

fn load_config() -> Result<Value, String> {
    let user = config::user_config_path();
    let local = config::local_config_path();
    config::load_embedded(DEFAULT_CONFIG, user.as_deref(), local.as_deref())
}

/// A dotted read: `get(&cfg, &["daemon", "socket"])`.
fn get<'a>(cfg: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = cfg;
    for k in path {
        cur = cur.get(*k)?;
    }
    Some(cur)
}

fn socket_path(cfg: &Value, given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(p.to_path_buf());
    }
    if let Some(s) = get(cfg, &["daemon", "socket"]).and_then(Value::as_str) {
        if !s.is_empty() {
            return Ok(PathBuf::from(s));
        }
    }
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(dir).join("skiffd.sock"));
    }
    Err("XDG_RUNTIME_DIR is not set; pass --socket".into())
}

fn open_store() -> Result<skiff_store::SkiffStore, String> {
    let dir = data_dir()?.join("store");
    skiff_store::SkiffStore::open(&dir).map_err(|e| format!("cannot open {}: {e}", dir.display()))
}

fn ctx_name(store: &skiff_store::SkiffStore) -> Result<String, String> {
    let ctx = store.state_text(0).map_err(|e| e.to_string())?;
    // an empty slot is the initial state, and the initial state has a name
    Ok(if ctx.is_empty() { "inbox".to_string() } else { ctx })
}

fn check() -> Result<(), String> {
    let store = open_store()?;
    let live = store.live_pages().map_err(|e| e.to_string())?;
    let epoch = store.epoch().map_err(|e| e.to_string())?;
    println!("{} pages open, epoch {epoch}, ctx {:?}", live.len(), ctx_name(&store)?);
    for (k, p) in live.iter().take(5) {
        println!("  #{} {} — {}", k.id, trim(&p.title, 60), trim(&p.url, 70));
    }

    let cfg = load_config()?;
    let keys = get(&cfg, &["keys"]).and_then(Value::as_object).map_or(0, |m| m.len());
    println!("config: {keys} keys bound");
    for (label, path) in [
        ("user", config::user_config_path()),
        ("local", config::local_config_path()),
    ] {
        match path {
            Some(p) if p.exists() => println!("  {label} layer: {}", p.display()),
            Some(p) => println!("  {label} layer: {} (absent)", p.display()),
            None => println!("  {label} layer: unknown"),
        }
    }
    if let Some(s) = get(&cfg, &["daemon", "socket"]).and_then(Value::as_str) {
        println!("  socket: {s}");
    }
    Ok(())
}

fn trim(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n { format!("{t}…") } else { t }
}

fn run(socket: Option<&Path>) -> Result<(), String> {
    let cfg = load_config()?;
    let path = socket_path(&cfg, socket)?;
    // One daemon per data directory, enforced by the OS rather than by a socket's existence: the
    // lock is taken before the socket is bound, so two `skiffd run` racing for the same store cannot
    // both win and interleave writes.
    let _lock = platform().lock_singleton(&data_dir()?)?;
    if path.exists() {
        // A stale socket is the one thing a socket cannot survive; a live daemon is not something
        // this should fight with. Refuse, and say which is which.
        match UnixStream::connect(&path) {
            Ok(_) => return Err(format!("{} is already serving", path.display())),
            Err(_) => std::fs::remove_file(&path)
                .map_err(|e| format!("stale socket {}: {e}", path.display()))?,
        }
    }
    let store = open_store()?;
    let listener = UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    println!("skiffd listening on {}", path.display());
    for conn in listener.incoming() {
        let mut s = conn.map_err(|e| e.to_string())?;
        let _ = serve(&mut s, &store);
    }
    Ok(())
}

/// One connection, one request line, one answer line. `{"verb": "..."}` in, `{"ok": true, ...}` out.
fn serve(s: &mut UnixStream, store: &skiff_store::SkiffStore) -> Result<(), String> {
    let mut line = String::new();
    let mut r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let req: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    let verb = req.get("verb").and_then(Value::as_str).unwrap_or("");
    let answer = match verb {
        "status" => json!({
            "ok": true,
            "epoch": store.epoch().map_err(|e| e.to_string())?,
            "open_pages": store.live_pages().map_err(|e| e.to_string())?.len(),
            "ctx": ctx_name(store)?,
        }),
        "pages" => {
            let limit = req.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            let rows: Vec<Value> = store
                .live_pages()
                .map_err(|e| e.to_string())?
                .iter()
                .take(limit)
                .map(|(k, p)| json!({ "id": k.id, "title": p.title, "url": p.url }))
                .collect();
            json!({ "ok": true, "pages": rows })
        }
        other => json!({ "ok": false, "err": format!("unknown verb {other:?}") }),
    };
    let mut text = answer.to_string();
    text.push('\n');
    s.write_all(text.as_bytes()).map_err(|e| e.to_string())
}
