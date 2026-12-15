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
use std::sync::{Arc, Mutex};

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use skiffd::client;
use skiffd::config;
use skiffd::os::platform;
use skiffd::verbs::{Verbs, ctx_name};
use skiffd::windows::Inventory;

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
    /// Send one verb to the daemon and print its answer (the CLI's half of the socket)
    Call {
        /// A request line: `{"verb":"/windows"}`
        request: String,
        /// Socket path; overrides `daemon { socket … }` and the default under $XDG_RUNTIME_DIR
        #[arg(long)]
        socket: Option<PathBuf>,
    },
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
        Cmd::Call { request, socket } => call(&request, socket.as_deref()),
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
    // A window owns no store. The daemon is the store's only writer (ADR-0002), and fjall's lock is what
    // enforces it — so this runs *before* CEF boots, and says out loud that there is nothing to talk to
    // rather than opening the store itself and dying on `FjallError: Locked` (or, worse, winning the lock
    // and leaving the daemon to die instead).
    let cfg = load_config()?;
    let socket = client::socket_path(&cfg, None)?;
    client::probe(&socket)?;
    let cache = window_cache()?;
    // Every verb this window sends travels the same socket a CLI call does: one line out, one line back.
    // It runs on CEF's UI thread (that is where the browser asks from), which is why a verb is a
    // few-hundred-microsecond local round trip and not a queue.
    let dispatcher = {
        let socket = socket.clone();
        Box::new(move |request: &str| match client::call(&socket, request) {
            Ok(answer) => answer,
            Err(e) => json!({ "ok": false, "err": e }).to_string(),
        })
    };
    // The registrations this process will take, one per window: each is a connection the daemon keeps, so
    // a click can be routed back here and nothing about the store crosses the wire.
    let registry = client::SocketRegistry::new(socket);
    let outcome = skiff_window::run(&cache, url, dispatcher, registry);
    // The daemon going away is a failure with a reason, not a window that quietly does nothing: the loop
    // ended because the data did.
    match skiff_window::lost() {
        Some(why) => Err(why),
        None => outcome,
    }
}

/// The CEF profile directory this window process gets, one per process.
///
/// A shared one is what a second window dies on: chromium's `ProcessSingleton` takes a lock inside the
/// profile directory, and a browser process that finds it forwards its request to the running one and
/// exits — `Opening in existing browser session.`, then `cef_initialize returned 0`. CEF's own rule is one
/// `root_cache_path` per process instance, so each window gets `cef-cache/w<pid>`, and the directories of
/// processes that are gone are swept on the way in.
///
/// The cost is that two window *processes* do not share cookies, because a profile is a profile. Windows
/// inside one process still share theirs, and the alternative — one process for every window — is the
/// spawn/supervise arrangement ADR-0002 deletes.
#[cfg(feature = "window")]
fn window_cache() -> Result<PathBuf, String> {
    let root = data_dir()?.join("cef-cache");
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mine = std::process::id();
    sweep_caches(&root, mine);
    Ok(root.join(format!("w{mine}")))
}

/// A profile directory belongs to a pid; a directory whose pid is gone is garbage.
///
/// Only `w<digits>` entries are considered: the CEF distribution's own files and the legacy shared profile
/// (`Cache/`, `cookies`, …) sit in the same parent and are none of this function's business.
#[cfg(feature = "window")]
fn sweep_caches(root: &Path, mine: u32) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix('w'))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == mine || alive(pid) {
            continue;
        }
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

/// Is `pid` a live process? Signal 0 is the check that cannot kill anything.
#[cfg(feature = "window")]
#[allow(unsafe_code)]
fn alive(pid: u32) -> bool {
    // SAFETY: `kill` with signal 0 performs the permission/existence check and delivers nothing.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn save(url: &str, title: Option<&str>, no_thumb: bool, ctx: Option<&str>) -> Result<(), String> {
    let request = json!({
        "verb": "/collect",
        "url": url,
        "title": title,
        "no_thumb": no_thumb,
        "ctx": ctx,
    })
    .to_string();
    // A running daemon owns the store, so asking it is not a shortcut — it is the only way to file a row
    // while one is running. With no daemon this falls back to opening the store here, which is what makes
    // `save` work from a cold shell (and from `skiff-url`, which must never need a browser process).
    let socket = load_config().ok().and_then(|cfg| client::socket_path(&cfg, None).ok());
    if let Some(socket) = socket
        && client::probe(&socket).is_ok()
    {
        let answer = client::call(&socket, &request)?;
        println!("{answer}");
        return Ok(());
    }
    let mut store = open_store()?;
    let answer = skiffd::save::save(&mut store, &data_dir()?, url, title, no_thumb, ctx)?;
    println!("{answer}");
    Ok(())
}

/// Send one verb to the daemon and print its answer. Also the launcher's liveness probe: `skiffd call
/// '{"verb":"status"}'` exits 0 when a daemon answers and non-zero when nothing is listening.
fn call(request: &str, socket: Option<&Path>) -> Result<(), String> {
    let cfg = load_config()?;
    let path = client::socket_path(&cfg, socket)?;
    println!("{}", client::call(&path, request)?);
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
    let dir = data_dir()?;
    // Which store this process actually opened, first line: a `SKIFF_HOME` in the environment
    // redirects the whole data directory, and "the index is empty" is then a wrong-path answer, not
    // a lost one. One line here is the difference between a data-loss scare and a five-second check.
    println!("store: {}", dir.join("store").display());
    let cfg = load_config()?;
    match open_store() {
        Ok(store) => {
            let live = store.live_pages().map_err(|e| e.to_string())?;
            println!("{} live pages, ctx {:?}", live.len(), ctx_name(&store)?);
            for (k, p) in live.iter().take(5) {
                println!("  #{} {} — {}", k.id, trim(&p.title, 60), trim(&p.url, 70));
            }
        }
        // A store that will not open is either broken or **already open by the daemon**, which is the one
        // process allowed to hold it. Asking that daemon is the honest answer, and it is what keeps
        // `check` useful while skiff is running — the old behaviour (`FjallError: Locked`, exit 1) is
        // exactly the message that made a live index look like a dead one.
        Err(e) => {
            let socket = client::socket_path(&cfg, None)?;
            let status = client::call(&socket, r#"{"verb":"status"}"#)
                .map_err(|_| format!("{e} (and no daemon is listening on {})", socket.display()))?;
            let status: Value = serde_json::from_str(&status).map_err(|x| x.to_string())?;
            if status.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(format!("{e} (the daemon on {} refused: {status})", socket.display()));
            }
            println!("  held by the daemon on {}", socket.display());
            println!(
                "{} live pages, ctx {:?}",
                status.get("open_pages").and_then(Value::as_u64).unwrap_or(0),
                status.get("ctx").and_then(Value::as_str).unwrap_or("")
            );
            let pages = client::call(&socket, r#"{"verb":"pages","limit":5}"#)?;
            let pages: Value = serde_json::from_str(&pages).map_err(|x| x.to_string())?;
            for row in pages["pages"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                println!(
                    "  #{} {} — {}",
                    row["id"].as_u64().unwrap_or(0),
                    trim(row["title"].as_str().unwrap_or(""), 60),
                    trim(row["url"].as_str().unwrap_or(""), 70)
                );
            }
        }
    }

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
    let path = client::socket_path(&cfg, socket)?;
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
    let inventory = Inventory::new();
    let verbs = Arc::new(Mutex::new(
        Verbs::new(open_store()?, cfg, data_dir()?).with_inventory(Arc::clone(&inventory)),
    ));
    let listener =
        UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    // This process is the store's only writer, and saying which store it holds is the same one line
    // `check` opens with: a `SKIFF_HOME` in the launching shell decides it, and a window's data looks
    // lost when it is in fact in another directory.
    println!("skiffd listening on {}", path.display());
    println!("store: {}", data_dir()?.join("store").display());
    // One thread per connection, because the connections are not alike: a CLI call is one line in and
    // one line out, while a window's registration stays open for as long as the window lives. Serving
    // them in order would let one open registration hold the socket every other caller needs.
    for conn in listener.incoming() {
        let mut s = conn.map_err(|e| e.to_string())?;
        let verbs = Arc::clone(&verbs);
        let inventory = Arc::clone(&inventory);
        std::thread::spawn(move || {
            let _ = serve(&mut s, &verbs, &inventory);
        });
    }
    Ok(())
}

/// One connection: the ordinary carrier, or a window's registration.
///
/// The ordinary case is one request line, one answer line — `verbs::dispatch` on the socket.
///
/// The window case is the same protocol with the connection kept: `{"verb":"/window_register","pid":N}`
/// is answered `{"ok":true,"window":"w1"}`, and that connection becomes the daemon's way back to the
/// window. Nothing about the shapes changes — the window reports what it holds with an ordinary verb
/// (`/window_pages`), and the daemon pushes frames that are ordinary requests (`/focus_page`,
/// `/window_open`) which the window hands to the same dispatcher a page's verb goes through. What a
/// registration adds is only *duration*: the connection ends when the window does, which is also how
/// the daemon learns the window is gone.
fn serve(s: &mut UnixStream, verbs: &Mutex<Verbs>, inventory: &Arc<Inventory>) -> Result<(), String> {
    let reader = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    let mut lines = Lines { reader };
    let Some(first) = lines.next()? else {
        return Ok(());
    };
    if let Some(pid) = register_pid(&first) {
        return registered(s, lines, verbs, inventory, pid);
    }
    let mut text = verbs
        .lock()
        .map_err(|e| e.to_string())?
        .dispatch(&first);
    text.push('\n');
    s.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Line-oriented reading over a connection: `None` is the peer closing, which is the only "gone" a
/// socket can report without a timeout.
struct Lines {
    reader: BufReader<UnixStream>,
}

impl Lines {
    fn next(&mut self) -> Result<Option<String>, String> {
        let mut line = String::new();
        let read = self
            .reader
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Ok(None);
        }
        Ok(Some(line.trim_end().to_string()))
    }
}

/// `Some(pid)` when this request is a window announcing itself.
fn register_pid(request: &str) -> Option<u32> {
    let value: Value = serde_json::from_str(request).ok()?;
    if value.get("verb")?.as_str()? != "/window_register" {
        return None;
    }
    Some(
        value
            .get("pid")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
    )
}

/// A registered window's channel: reports in, frames out, and the end of the connection is the
/// end of the registration.
fn registered(
    s: &mut UnixStream,
    mut lines: Lines,
    verbs: &Mutex<Verbs>,
    inventory: &Arc<Inventory>,
    pid: u32,
) -> Result<(), String> {
    // One writer for both directions (the daemon's frames and the answers to this window's reports),
    // so a frame cannot land in the middle of an answer line.
    let out = Arc::new(Mutex::new(s.try_clone().map_err(|e| e.to_string())?));
    let reply = {
        let out = Arc::clone(&out);
        move |text: &str| -> Result<(), String> {
            let mut w = out.lock().map_err(|e| e.to_string())?;
            w.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            w.write_all(b"\n").map_err(|e| e.to_string())?;
            w.flush().map_err(|e| e.to_string())
        }
    };
    let sink = {
        let reply = reply.clone();
        Arc::new(move |frame: &str| reply(frame))
    };
    let id = inventory.register(pid, sink);
    reply(&format!(r#"{{"ok":true,"window":"{id}"}}"#))?;
    println!("window {id} registered (pid {pid})");
    let outcome = watch(&mut lines, verbs, inventory, &id, &reply);
    inventory.unregister(&id);
    println!("window {id} gone");
    outcome
}

/// The registration's life: every line is a report or an ordinary verb until the peer closes.
fn watch(
    lines: &mut Lines,
    verbs: &Mutex<Verbs>,
    inventory: &Arc<Inventory>,
    id: &str,
    reply: &dyn Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    loop {
        let Some(line) = lines.next()? else {
            return Ok(());
        };
        if line.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        match value.get("verb").and_then(Value::as_str).unwrap_or("") {
            // What this window holds, replacing the last report. `console` rides along because the
            // process that holds the console is the one asked to open pages nobody holds.
            "/window_pages" => {
                let console = value
                    .get("console")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let pages: Vec<(u64, String)> = value
                    .get("pages")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                let page_id = row.get("page_id")?.as_u64()?;
                                let target = row.get("target_id")?.as_str()?.to_string();
                                Some((page_id, target))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                inventory.update(id, pages, console);
                reply(r#"{"ok":true}"#)?;
            }
            "/window_unregister" => {
                reply(r#"{"ok":true}"#)?;
                return Ok(());
            }
            // Anything else on this connection is an ordinary verb — a window that reaches the store
            // through this process rather than holding it does exactly this.
            _ => {
                let mut text = verbs
                    .lock()
                    .map_err(|e| e.to_string())?
                    .dispatch(&line);
                text.push('\n');
                reply(text.trim_end())?;
            }
        }
    }
}
