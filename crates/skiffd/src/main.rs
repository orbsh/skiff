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
use serde_json::Value;

use skiffd::config;
use skiffd::os::platform;
use skiffd::verbs::{Verbs, ctx_name};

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
    /// Render a page off-screen and write a thumbnail (no window, no focus, shares the session)
    #[cfg(feature = "window")]
    Collect {
        /// The page to render
        url: String,
        /// Where the image goes
        #[arg(long)]
        out: PathBuf,
        /// Keep the page scripts (hints, rail, scrollbar): a preview of what a tab would draw
        #[arg(long)]
        scripts: bool,
    },
    /// Export pages as markdown, one after another, with no window (the migration batch)
    #[cfg(feature = "window")]
    Md {
        /// The pages to export; `--from-store` takes them from the store instead
        urls: Vec<String>,
        /// Every page the store knows, in the order it opened them
        #[arg(long)]
        from_store: bool,
        /// Stop after this many pages
        #[arg(long)]
        limit: Option<usize>,
    },
    /// File a link without opening it: a row now, title and picture in the background
    Save {
        /// The page to file
        url: String,
        /// A title the caller already knows (an agent writing a brief)
        #[arg(long)]
        title: Option<String>,
        /// Do not take a picture: a brief or a digest has nothing to look at
        #[arg(long)]
        no_thumb: bool,
        /// Situation leaf (default: the store's current ctx)
        #[arg(long)]
        ctx: Option<String>,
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
        Cmd::Save { url, title, no_thumb, ctx } => save(&url, title.as_deref(), no_thumb, ctx.as_deref()),
        Cmd::Run { socket } => run(socket.as_deref()),
        #[cfg(feature = "window")]
        Cmd::Cef => cef(),
        #[cfg(feature = "window")]
        Cmd::Window { url } => window(url.as_deref().unwrap_or("about:blank")),
        #[cfg(feature = "window")]
        Cmd::Collect { url, out, scripts } => collect(&url, &out, scripts),
        #[cfg(feature = "window")]
        Cmd::Md {
            urls,
            from_store,
            limit,
        } => md(urls, from_store, limit),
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
fn collect(url: &str, out: &Path, scripts: bool) -> Result<(), String> {
    let cache = data_dir()?.join("cef-cache");
    let answer = skiff_window::collect(&cache, url, out, scripts)?;
    println!("{answer}");
    Ok(())
}

#[cfg(feature = "window")]
fn md(urls: Vec<String>, from_store: bool, limit: Option<usize>) -> Result<(), String> {
    let cache = data_dir()?.join("cef-cache");
    let mut list = urls;
    if from_store {
        let store = open_store()?;
        for (_, page) in store.live_pages().map_err(|e| e.to_string())? {
            let url = page.url.trim().to_string();
            if url.starts_with("http") && !list.contains(&url) {
                list.push(url);
            }
        }
    }
    if let Some(limit) = limit {
        list.truncate(limit);
    }
    if list.is_empty() {
        return Err("nothing to export: pass urls or --from-store".into());
    }
    let verbs = std::cell::RefCell::new(Verbs::new(open_store()?, load_config()?, data_dir()?));
    let answer = skiff_window::batch(
        &cache,
        list,
        Box::new(move |request| verbs.borrow_mut().dispatch(request)),
    )?;
    println!("{answer}");
    Ok(())
}

#[cfg(feature = "window")]
fn window(url: &str) -> Result<(), String> {
    let cache = data_dir()?.join("cef-cache");
    // The store lives in this closure, so the console's verbs and the CLI's verbs read the same one,
    // in the same process (ADR-0002). It runs on CEF's UI thread — this thread — so nothing has to be
    // shared across threads or locked.
    let verbs = std::cell::RefCell::new(Verbs::new(open_store()?, load_config()?, data_dir()?));
    skiff_window::run(
        &cache,
        url,
        Box::new(move |request| verbs.borrow_mut().dispatch(request)),
    )
}

fn save(url: &str, title: Option<&str>, no_thumb: bool, ctx: Option<&str>) -> Result<(), String> {
    let mut store = open_store()?;
    let answer = skiffd::save::save(&mut store, &data_dir()?, url, title, no_thumb, ctx)?;
    println!("{answer}");
    Ok(())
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
    let store = skiff_store::SkiffStore::open(&dir)
        .map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
    seal_store_fds(&dir);
    Ok(store)
}

/// Close the store's descriptors across `exec`.
///
/// CEF creates its helper processes by forking this one and exec'ing itself. A fork copies every open
/// descriptor, and only `FD_CLOEXEC` keeps it from surviving the exec — which fjall does not set. The
/// copies then hold the store's lock with no browser left to release it: the next `skiffd` is told
/// `FjallError: Locked` by a process nobody started, and nothing in `ps` looks guilty because the
/// holder is a child that outlived its parent.
#[allow(unsafe_code)]
fn seal_store_fds(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(target) = std::fs::read_link(entry.path()) else {
            continue;
        };
        if !target.starts_with(dir) {
            continue;
        }
        // SAFETY: `fd` is this process's own descriptor and the flag change cannot fail destructively.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

fn check() -> Result<(), String> {
    let store = open_store()?;
    let live = store.live_pages().map_err(|e| e.to_string())?;
    println!("{} live pages, ctx {:?}", live.len(), ctx_name(&store)?);
    for (k, p) in live.iter().take(5) {
        println!("  #{} {} — {}", k.id, trim(&p.title, 60), trim(&p.url, 70));
    }

    let cfg = load_config()?;
    let keys = get(&cfg, &["keys"])
        .and_then(Value::as_object)
        .map_or(0, |m| m.len());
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
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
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
    let mut verbs = Verbs::new(open_store()?, load_config()?, data_dir()?);
    let listener =
        UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    println!("skiffd listening on {}", path.display());
    for conn in listener.incoming() {
        let mut s = conn.map_err(|e| e.to_string())?;
        let _ = serve(&mut s, &mut verbs);
    }
    Ok(())
}

/// One connection, one request line, one answer line — the socket carrier of `verbs::dispatch`.
fn serve(s: &mut UnixStream, verbs: &mut Verbs) -> Result<(), String> {
    let mut line = String::new();
    let mut r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let mut text = verbs.dispatch(&line);
    text.push('\n');
    s.write_all(text.as_bytes()).map_err(|e| e.to_string())
}
