//! skiffd — the process (docs/ADR-0002-one-process.md).
//!
//! Right now it holds two things: the store it was given (copied from mudra, same okm revision) and
//! one socket every other component talks to. The windows arrive with CEF; when they do, they are
//! this process's windows, not a service it spawns.
//!
//! `check` reads the store and prints what it found — that is the migration check from
//! docs/MIGRATION.md, not a debugging helper: the copied store either opens at the pinned revision or
//! the copy is wrong.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

#[derive(Parser)]
#[command(name = "skiffd", about = "skiff's process: store, verbs, windows")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Read the store and report what is in it (the migration check)
    Check,
    /// Serve the verb socket
    Run {
        /// Socket path; defaults to $XDG_RUNTIME_DIR/skiffd.sock
        #[arg(long)]
        socket: Option<PathBuf>,
    },
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let out = match cli.cmd {
        Cmd::Check => check(),
        Cmd::Run { socket } => run(socket.as_deref()),
    };
    match out {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skiffd: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `$SKIFF_HOME`, else `$XDG_DATA_HOME/skiff`, else `~/.local/share/skiff`.
fn data_dir() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("SKIFF_HOME") {
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(p).join("skiff"));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join(".local/share/skiff"))
}

fn socket_path(given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(p.to_path_buf());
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
    Ok(())
}

fn trim(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n { format!("{t}…") } else { t }
}

fn run(socket: Option<&Path>) -> Result<(), String> {
    let path = socket_path(socket)?;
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
    let listener =
        UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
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
