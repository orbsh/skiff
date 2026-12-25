//! skiffd — the process (docs/ADR-0002-one-process.md).
//!
//! It holds the store it was given (copied from mudra), the config it reads, and one socket every
//! other component talks to. The windows arrive with CEF; when they do, they are this process's
//! windows, not a service it spawns.
//!
//! `check` reads the store and the config and prints what it found — that is the migration check
//! from docs/MIGRATION.md, not a debugging helper: the copied store either opens or the copy is
//! wrong.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use skiff_ipc::{Listener, Stream};
use skiffd::client;
use skiffd::config;
use skiffd::os::platform;
use skiffd::verbs::{Verbs, ctx_name};
use skiffd::windows::Inventory;

/// The default layer, inside the binary. A daemon whose config depends on where its executable sits
/// is a daemon that breaks the first time it is moved (or run through a symlink, or from a store
/// path), so the shipped defaults are compiled in and only the user's two layers are read from disk.
const DEFAULT_CONFIG: &str = include_str!("../../../default.kdl");

#[derive(Parser)]
#[command(name = "skiffd", about = "skiff's process: store, verbs, windows")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum TagCmd {
    /// Print the tag forest (with contexts and current ctx)
    #[command(alias = "list", alias = "ls")]
    Show,
    /// Create a tag (`--parent -1` makes a root)
    Add {
        name: String,
        #[arg(long, default_value_t = -1, allow_negative_numbers = true)]
        parent: i64,
    },
    /// Rename a tag by id
    Rename { tag_id: u32, name: String },
    /// Delete a tag by id
    #[command(alias = "delete", alias = "rm")]
    Remove { tag_id: u32 },
    /// Move a tag under another parent
    #[command(alias = "mv")]
    Move {
        tag_id: u32,
        #[arg(long, allow_negative_numbers = true)]
        parent: i64,
    },
    /// Replace a page's tags with the given ids (empty clears them)
    #[command(alias = "set")]
    Assign { page_id: u64, tag_ids: Vec<u32> },
}

#[derive(Subcommand)]
enum AdblockCmd {
    /// Print the store's ad rules and the file list
    #[command(alias = "ls")]
    List,
    /// Add or update one DNR `urlFilter` rule
    Add {
        filter: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        disabled: bool,
    },
    /// Remove one rule by its exact filter
    #[command(alias = "delete", alias = "rm")]
    Remove { filter: String },
}

#[derive(Subcommand)]
enum Cmd {
    /// Boot CEF and enter its message loop (no window — proves the renderer starts inside skiffd)
    #[cfg(feature = "window")]
    Cef,
    /// Open a window in the browser process that is running (starting one if it is not)
    ///
    /// One browser process, many windows: the second window is a verb to the process that is already up,
    /// not a second CEF boot, so every window of the session shares one profile (cookies, logins). With
    /// no URL the window is the last session's pages when this call starts the process, and the index
    /// page when one is already running.
    #[cfg(feature = "window")]
    Window {
        /// Defaults to the last session (or the index page) — nothing here means "as I left it"
        url: Option<String>,
    },
    /// Run the browser process: one profile, and every window (`window` starts it; you rarely do)
    #[cfg(feature = "window")]
    Browse,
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
        /// Print the page's markdown to stdout instead of writing a file (takes one url)
        #[arg(long)]
        stdout: bool,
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
    /// Print this executable's path (the launcher compares it with the running daemon's `/status`)
    Exe,
    /// Open a URL in the browser's current window (daemon `/open`)
    Open {
        /// The URL to open
        url: String,
        /// Attach the URL to an existing page row
        #[arg(long)]
        page_id: Option<u64>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Switch the console tab to one of its surfaces
    ///
    /// Surfaces: page, tag, event, extractor, adblock, modifier, profile, proxy, hook, setting, about.
    Ui {
        view: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// List the contexts, or switch the current one to a `situation` leaf
    Ctx {
        /// A leaf under `situation`; omitted = print the current context and the leaves
        ctx: Option<String>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Read or edit the tag forest
    Tag {
        #[command(subcommand)]
        cmd: TagCmd,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Read or edit ad-block filters
    Adblock {
        #[command(subcommand)]
        cmd: AdblockCmd,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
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
        Cmd::Exe => std::env::current_exe()
            .map_err(|e| e.to_string())
            .map(|p| println!("{}", p.display())),
        Cmd::Call { request, socket } => call(&request, socket.as_deref()),
        Cmd::Open {
            url,
            page_id,
            socket,
        } => open_verb(&url, page_id, socket.as_deref()),
        Cmd::Ui { view, socket } => ui_verb(&view, socket.as_deref()),
        Cmd::Ctx { ctx, socket } => ctx_verb(ctx.as_deref(), socket.as_deref()),
        Cmd::Tag { cmd, socket } => tag_cmd(cmd, socket.as_deref()),
        Cmd::Adblock { cmd, socket } => adblock_cmd(cmd, socket.as_deref()),
        Cmd::Save {
            url,
            title,
            no_thumb,
            ctx,
        } => save(&url, title.as_deref(), no_thumb, ctx.as_deref()),
        Cmd::Run { socket } => run(socket.as_deref()),
        #[cfg(feature = "window")]
        Cmd::Cef => cef(),
        #[cfg(feature = "window")]
        Cmd::Window { url } => window(url.as_deref()),
        #[cfg(feature = "window")]
        Cmd::Browse => browse(),
        #[cfg(feature = "window")]
        Cmd::Collect { url, out, scripts } => collect(&url, &out, scripts),
        #[cfg(feature = "window")]
        Cmd::Md {
            urls,
            from_store,
            limit,
            stdout,
        } => md(urls, from_store, limit, stdout),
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
    if let Ok(cfg) = load_config()
        && let Ok(socket) = client::socket_path(&cfg, None)
    {
        let control = skiff_window::host::socket_path(&socket);
        if skiff_window::host::alive(&control) {
            let answer = skiff_window::host::request_with_timeout(
                &control,
                &json!({ "verb": "/osr_capture", "url": url, "out": out.to_string_lossy(), "scripts": scripts }),
                std::time::Duration::from_secs(32),
            )?;
            println!("{answer}");
            return Ok(());
        }
    }
    skiff_window::set_proxy(store_proxy().as_deref());
    skiff_window::set_proxy_rules(store_proxy_rules());
    let cache = profile_dir()?;
    let answer = skiff_window::collect(&cache, url, out, scripts)?;
    println!("{answer}");
    Ok(())
}

/// The store's `browserProxy` setting for offline collectors: ask the daemon's merged config when
/// it is alive, else open the store (fails harmlessly if the daemon holds the lock).
#[cfg(feature = "window")]
fn store_proxy() -> Option<String> {
    if let Ok(cfg) = load_config()
        && let Ok(socket) = client::socket_path(&cfg, None)
        && let Ok(answer) = client::call(&socket, r#"{ "verb": "/config" }"#)
        && let Ok(value) = serde_json::from_str::<Value>(&answer)
        && let Some(proxy) = value
            .get("config")
            .and_then(|c| c.get("browserProxy"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
    {
        return Some(proxy.to_string());
    }
    if let Ok(store) = open_store()
        && let Ok(Some((_, setting))) = store.setting_by_key("browserProxy")
    {
        let proxy = setting.value.trim().to_string();
        if !proxy.is_empty() {
            return Some(proxy);
        }
    }
    None
}

#[cfg(feature = "window")]
fn proxy_rules_from_config(config: &Value) -> Vec<(String, String)> {
    config
        .get("proxyRules")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|r| r.get("enabled").and_then(Value::as_u64).unwrap_or(1) != 0)
                .filter_map(|r| {
                    let domain = r.get("domain").and_then(Value::as_str)?.trim().to_string();
                    let proxy = r.get("proxy").and_then(Value::as_str)?.trim().to_string();
                    (!proxy.is_empty()).then_some((domain, proxy))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(feature = "window")]
fn store_proxy_rules() -> Vec<(String, String)> {
    if let Ok(cfg) = load_config()
        && let Ok(socket) = client::socket_path(&cfg, None)
        && let Ok(answer) = client::call(&socket, r#"{ "verb": "/config" }"#)
        && let Ok(value) = serde_json::from_str::<Value>(&answer)
        && let Some(config) = value.get("config")
    {
        return proxy_rules_from_config(config);
    }
    if let Ok(store) = open_store()
        && let Ok(rows) = store.proxy_rules_all()
    {
        return rows
            .into_iter()
            .filter(|(_, r)| r.enabled != 0)
            .map(|(_, r)| (r.domain, r.proxy))
            .collect();
    }
    Vec::new()
}

#[cfg(feature = "window")]
fn md(
    urls: Vec<String>,
    from_store: bool,
    limit: Option<usize>,
    stdout: bool,
) -> Result<(), String> {
    let cache = profile_dir()?;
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
    if stdout && (from_store || list.len() != 1) {
        return Err("md --stdout takes one url (no --from-store)".into());
    }
    if let Ok(cfg) = load_config()
        && let Ok(socket) = client::socket_path(&cfg, None)
    {
        let control = skiff_window::host::socket_path(&socket);
        if skiff_window::host::alive(&control) {
            let budget = std::time::Duration::from_secs((list.len() as u64 * 32).max(60));
            let answer = skiff_window::host::request_with_timeout(
                &control,
                &json!({ "verb": "/osr_batch", "urls": list, "inline": stdout }),
                budget,
            )?;
            if stdout {
                return print_inline_markdown(&answer);
            }
            println!("{answer}");
            return Ok(());
        }
    }
    skiff_window::set_proxy(store_proxy().as_deref());
    skiff_window::set_proxy_rules(store_proxy_rules());
    let verbs = std::cell::RefCell::new(Verbs::new(open_store()?, load_config()?, data_dir()?));
    let answer = skiff_window::batch(
        &cache,
        list,
        Box::new(move |request| verbs.borrow_mut().dispatch(request)),
        stdout,
    )?;
    if stdout {
        let value: Value = serde_json::from_str(&answer)
            .map_err(|e| format!("batch answered {answer:?}, which is not JSON: {e}"))?;
        return print_inline_markdown(&value);
    }
    println!("{answer}");
    Ok(())
}

/// The answer of an inline batch: print the page's markdown, or say why there is none.
#[cfg(feature = "window")]
fn print_inline_markdown(answer: &Value) -> Result<(), String> {
    if answer.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(answer
            .get("err")
            .and_then(Value::as_str)
            .unwrap_or("the export failed")
            .to_string());
    }
    let markdown = answer
        .get("results")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("markdown"))
        .and_then(Value::as_str);
    if let Some(markdown) = markdown {
        print!("{markdown}");
        if !markdown.ends_with('\n') {
            println!();
        }
        return Ok(());
    }
    let errors: Vec<&str> = answer
        .get("errors")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if errors.is_empty() {
        Err(format!("no markdown: {answer}"))
    } else {
        Err(errors.join("; "))
    }
}

/// Open a window on `url`, in the one browser process — starting it only when nothing answers.
///
/// A window owns no store. The daemon is the store's only writer (ADR-0002), and fjall's lock is what
/// enforces it — so the probe runs *before* anything boots a renderer, and says out loud that there is
/// nothing to talk to rather than opening the store itself and dying on `FjallError: Locked`.
///
/// The window itself is not made here: it is a `/window_open` over the browser process's control socket
/// (`skiff_window::host`), because chromium has exactly one browser process per profile and a second one
/// exits with `Opening in existing browser session.` and no window. So the second `skiffd window` of a
/// session adds a window to the process that is already running, and only the first one starts it —
/// which is also the difference between two windows that share cookies and two that do not.
///
/// No `url` is not "about:blank": it is the browser as the reader left it. When this call is what starts
/// the process, its first window restores the last session (`/session` on the daemon); when one is
/// already serving, the window is the index page.
#[cfg(feature = "window")]
fn window(url: Option<&str>) -> Result<(), String> {
    let cfg = load_config()?;
    let socket = client::socket_path(&cfg, None)?;
    client::probe(&socket)?;
    let control = skiff_window::host::socket_path(&socket);
    let answer = match url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => skiff_window::host::ensure_window(&control, url, start_browser)?,
        None => skiff_window::host::ensure_restored(&control, start_browser)?,
    };
    println!("{answer}");
    Ok(())
}

/// Run the browser process: one CEF process, one profile, every window.
///
/// This is what `skiffd window` starts when nothing answers, and it outlives the command that started it
/// (the windows outlive the terminal). It ends with its last window: `app::on_window_destroyed` quits the
/// message loop when the count reaches zero, and the daemon learns each window is gone from the lease EOF
/// its registration rides on.
#[cfg(feature = "window")]
fn browse() -> Result<(), String> {
    // A browser process is a **client** of the daemon, exactly as a window process was: pages are rows in
    // a store this process does not open, so "no daemon" is said here, before CEF boots and before the
    // profile is touched.
    let cfg = load_config()?;
    let socket = client::socket_path(&cfg, None)?;
    client::probe(&socket)?;
    // The daemon folds the store's setting overrides over the file layers; ask it for the merged
    // config before CEF boots so the very first keypress sees the configured keymap and the first
    // page sees the configured proxy (`browserProxy` lives in the store, not in config.kdl).
    if let Ok(answer) = client::call(&socket, r#"{ "verb": "/config" }"#)
        && let Ok(value) = serde_json::from_str::<Value>(&answer)
        && let Some(merged) = value.get("config")
    {
        skiff_window::set_keybindings(merged);
        skiff_window::set_proxy(
            merged
                .get("browserProxy")
                .and_then(Value::as_str)
                .map(str::trim),
        );
        skiff_window::set_proxy_rules(proxy_rules_from_config(merged));
    }
    // The navigation gate: CEF's OnBeforeBrowse asks the daemon before every top-level http(s)
    // navigation; the daemon runs the extension host's 200 ms verdict budget and fails open. The
    // client budget is slightly larger than the host's so a busy daemon still gets its answer in.
    {
        let gate_socket = socket.clone();
        skiff_window::set_navigation_gate(Arc::new(move |url: &str, ctx: &str| {
            let request = json!({ "verb": "/before_navigate", "url": url, "ctx": ctx }).to_string();
            let Ok(answer) = client::call_within(
                &gate_socket,
                &request,
                std::time::Duration::from_millis(250),
            ) else {
                return skiff_window::NavVerdict::Allow;
            };
            let Ok(value) = serde_json::from_str::<Value>(&answer) else {
                return skiff_window::NavVerdict::Allow;
            };
            match value.get("verdict").and_then(Value::as_str) {
                Some("deny") => skiff_window::NavVerdict::Deny {
                    by: value
                        .get("by")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                },
                Some("redirect") => match value.get("to").and_then(Value::as_str) {
                    Some(to) if !to.is_empty() => {
                        skiff_window::NavVerdict::Redirect(to.to_string())
                    }
                    _ => skiff_window::NavVerdict::Allow,
                },
                _ => skiff_window::NavVerdict::Allow,
            }
        }));
    }
    let control = skiff_window::host::socket_path(&socket);
    // One browser process per data directory, enforced by the OS. Not a nicety: chromium's
    // `ProcessSingleton` would refuse the second one later and with no readable error, and the loser would
    // otherwise remove the live socket of the winner and bind its own.
    let _lock = platform().lock_path(
        &data_dir()?.join("browser.lock"),
        "another browser process is already running (it holds this lock)",
    )?;
    let profile = profile_dir()?;
    println!(
        "skiffd browser {} — windows on request, profile {}",
        std::process::id(),
        profile.display()
    );
    // Every verb a page sends travels the same socket a CLI call does: one line out, one line back.
    let dispatcher: Arc<dyn Fn(&str) -> String + Send + Sync> = {
        let socket = socket.clone();
        Arc::new(move |request: &str| match client::call(&socket, request) {
            Ok(answer) => answer,
            Err(e) => json!({ "ok": false, "err": e }).to_string(),
        })
    };
    // Synchronous browser-side checks (pin state, rail geometry, session hold) run on CEF's UI
    // thread; a dead daemon must fail them open in a fraction of a second rather than freeze the
    // entire window for the client's 60 s call budget.
    let fast_dispatcher: Arc<dyn Fn(&str) -> String + Send + Sync> = {
        let socket = socket.clone();
        Arc::new(move |request: &str| {
            match client::call_within(&socket, request, std::time::Duration::from_millis(250)) {
                Ok(answer) => answer,
                Err(e) => json!({ "ok": false, "err": e }).to_string(),
            }
        })
    };
    skiff_window::set_fast_invoke(fast_dispatcher);
    // The registrations this process will take, one per window: each is a connection the daemon keeps, so
    // a click can be routed back here and nothing about the store crosses the wire.
    let registry = client::SocketRegistry::new(socket);
    // The compositor's half of raising a window: CEF's own activate covers X11/macOS/Windows, a
    // Wayland compositor needs its own call, keyed by the window title (which carries the instance
    // number).
    skiff_window::attach_desktop(std::sync::Arc::new(WmDesktop(std::sync::Mutex::new(
        skiffd::wm::detect(),
    ))));
    let outcome = skiff_window::host(&profile, &control, dispatcher, registry);
    // The daemon going away is a failure with a reason, not a window that quietly does nothing.
    match skiff_window::lost() {
        Some(why) => Err(why),
        None => outcome,
    }
}

/// The `skiff_window::Desktop` seam over the compositor backend: find the window by its instance
/// title and focus it.
#[cfg(feature = "window")]
struct WmDesktop(std::sync::Mutex<Box<dyn skiffd::wm::Wm>>);

#[cfg(feature = "window")]
impl skiff_window::Desktop for WmDesktop {
    fn raise(&self, title: &str, pid: u32) {
        let outcome = match self.0.lock() {
            Ok(mut wm) => wm.raise(title, pid),
            Err(e) => Err(format!("wm lock: {e}")),
        };
        if let Err(e) = outcome {
            skiff_window::trace(&format!("raise {title:?}: {e}"));
        }
    }

    fn clipboard(&self, text: &str) -> Result<(), String> {
        skiffd::os::platform().set_clipboard(text)
    }
}

/// The CEF profile of the one browser process.
///
/// There used to be one per window *process* — `cef-cache/w<pid>`, with the directories of dead pids swept
/// on the way in — because chromium's `ProcessSingleton` takes a lock inside the profile and a second
/// process sharing it forwards its request to the first and exits: `Opening in existing browser session.`,
/// then `cef_initialize returned 0`, no window and no error the user could read. With one browser process
/// there is exactly one profile, and that is the point: two windows actually share cookies, logins and
/// storage. Do not reintroduce a pid in this path.
///
/// Off-screen collection and batch export use the same profile when no browser process is running
/// (the cookie jar carries over into the next browser); when one is running, the daemon asks that
/// process over its control socket (`/osr_capture`, `/osr_batch`) instead of starting a second CEF
/// process — a different `root_cache_path` is a different singleton and a cold session.
#[cfg(feature = "window")]
fn profile_dir() -> Result<PathBuf, String> {
    let dir = data_dir()?.join("cef-cache").join("profile");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// Start the browser process for `control`, detached, and wait until it answers on that socket.
///
/// Detached (`setsid`) because it is not this command's child in any sense that matters: the windows it
/// hosts outlive the shell that opened the first one, and closing that shell must not take the browser
/// with it. Its output goes to a log for the same reason — the process outlives the terminal its first
/// error would have been printed to.
#[cfg(feature = "window")]
fn start_browser(control: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let log = browser_log();
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("{}: {e}", log.display()))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("browse")
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone().map_err(|e| e.to_string())?)
        .stderr(out);
    let pid = platform()
        .spawn_detached_session(&mut cmd)
        .map_err(|e| format!("cannot start the browser process: {e}"))?;
    // Wait for an *answer*, not for the socket file: `/host_status` is the same round trip a window request
    // makes, so a socket that answers means the process can open a window.
    let deadline = std::time::Instant::now() + START_TIMEOUT;
    let mut gone = None;
    loop {
        if skiff_window::host::alive(control) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        // An exited child is not automatically a failure: two `skiffd window` starting at once means one
        // browser process and one loser, and the winner's socket is about to answer. Give it a moment.
        if gone.is_none() && platform().pid_alive(pid) == Some(false) {
            gone = Some(std::time::Instant::now() + START_GRACE);
        }
        if gone.is_some_and(|g| std::time::Instant::now() >= g) {
            break;
        }
        std::thread::sleep(START_POLL);
    }
    // Nothing came up, so nothing is worth keeping: a browser process with no window and no socket is a
    // process nobody can see or reach.
    let _ = platform().terminate(pid);
    Err(format!(
        "the browser process did not come up (pid {pid}, control socket {}): see {}",
        control.display(),
        log.display()
    ))
}

/// How long `window` waits for a browser process it just started.
#[cfg(feature = "window")]
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// How long to keep watching the socket after the child it started has exited (a sibling may have won).
#[cfg(feature = "window")]
const START_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg(feature = "window")]
const START_POLL: std::time::Duration = std::time::Duration::from_millis(25);

/// Where a started browser process writes what it would have printed.
///
/// `$XDG_STATE_HOME/skiff/browser.log`, as the launcher does for the daemon: a log of a process nobody
/// launched by hand belongs with the session's other logs, not in the data directory.
#[cfg(feature = "window")]
fn browser_log() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    state.join("skiff/browser.log")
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
    let socket = load_config()
        .ok()
        .and_then(|cfg| client::socket_path(&cfg, None).ok());
    if let Some(socket) = socket
        && client::probe(&socket).is_ok()
    {
        let answer = client::call(&socket, &request)?;
        println!("{answer}");
        return Ok(());
    }
    let mut store = open_store()?;
    #[cfg(feature = "window")]
    let control = load_config()
        .ok()
        .and_then(|cfg| client::socket_path(&cfg, None).ok())
        .map(|s| skiff_window::host::socket_path(&s));
    #[cfg(not(feature = "window"))]
    let control: Option<PathBuf> = None;
    let answer = skiffd::save::save(
        &mut store,
        &data_dir()?,
        url,
        title,
        no_thumb,
        ctx,
        control.as_deref(),
    )?;
    println!("{answer}");
    Ok(())
}

/// Send one verb to the daemon and parse its answer. The CLI commands (`open`, `ui`, `ctx`,
/// `tag`, `adblock`) are thin clients of the same socket `call` speaks (ADR-0002): `ok:false`
/// becomes an error with the daemon's own sentence, so a refusal is a non-zero exit.
fn daemon_call(request: &Value, socket: Option<&Path>) -> Result<Value, String> {
    let cfg = load_config()?;
    let path = client::socket_path(&cfg, socket)?;
    let answer = client::call(&path, &request.to_string())?;
    let value: Value = serde_json::from_str(&answer)
        .map_err(|e| format!("daemon answered {answer:?}, which is not JSON: {e}"))?;
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(value
            .get("err")
            .and_then(Value::as_str)
            .unwrap_or("daemon refused the request")
            .to_string());
    }
    Ok(value)
}

fn open_verb(url: &str, page_id: Option<u64>, socket: Option<&Path>) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("open needs a url".into());
    }
    let mut request = json!({ "verb": "/open", "url": url });
    if let Some(id) = page_id {
        request["page_id"] = json!(id);
    }
    println!("{}", daemon_call(&request, socket)?);
    Ok(())
}

fn ui_verb(view: &str, socket: Option<&Path>) -> Result<(), String> {
    let view = view.trim();
    if view.is_empty() {
        return Err("ui needs a surface: page, tag, event, extractor, adblock, modifier, profile, proxy, hook, setting, about".into());
    }
    println!(
        "{}",
        daemon_call(&json!({ "verb": "/console_view", "view": view }), socket)?
    );
    Ok(())
}

fn ctx_verb(ctx: Option<&str>, socket: Option<&Path>) -> Result<(), String> {
    match ctx {
        Some(ctx) => {
            let ctx = ctx.trim();
            if ctx.is_empty() {
                return Err("ctx needs a name, or no argument to list".into());
            }
            println!(
                "{}",
                daemon_call(&json!({ "verb": "/ctx_set", "ctx": ctx }), socket)?
            );
        }
        None => {
            let forest = daemon_call(&json!({ "verb": "/forest" }), socket)?;
            println!(
                "{}",
                json!({
                    "ok": true,
                    "current": forest.get("current").cloned().unwrap_or(Value::Null),
                    "contexts": forest.get("contexts").cloned().unwrap_or(json!([])),
                })
            );
        }
    }
    Ok(())
}

fn tag_cmd(cmd: TagCmd, socket: Option<&Path>) -> Result<(), String> {
    let request = match cmd {
        TagCmd::Show => json!({ "verb": "/forest" }),
        TagCmd::Add { name, parent } => {
            json!({ "verb": "/create_tag", "name": name, "parent_id": parent })
        }
        TagCmd::Rename { tag_id, name } => {
            json!({ "verb": "/tag_rename", "tag_id": tag_id, "name": name })
        }
        TagCmd::Remove { tag_id } => json!({ "verb": "/tag_delete", "tag_id": tag_id }),
        TagCmd::Move { tag_id, parent } => {
            json!({ "verb": "/tag_move", "tag_id": tag_id, "parent_id": parent })
        }
        TagCmd::Assign { page_id, tag_ids } => {
            json!({ "verb": "/set_tags", "page_id": page_id, "tag_ids": tag_ids })
        }
    };
    println!("{}", daemon_call(&request, socket)?);
    Ok(())
}

fn adblock_cmd(cmd: AdblockCmd, socket: Option<&Path>) -> Result<(), String> {
    let request = match cmd {
        AdblockCmd::List => json!({ "verb": "/adblock_list" }),
        AdblockCmd::Add {
            filter,
            note,
            disabled,
        } => {
            let mut req = json!({
                "verb": "/adblock_set",
                "filter": filter,
                "enabled": if disabled { 0 } else { 1 },
            });
            if let Some(note) = note {
                req["note"] = json!(note);
            } else {
                req["note"] = json!(null);
            }
            req
        }
        AdblockCmd::Remove { filter } => json!({ "verb": "/adblock_delete", "filter": filter }),
    };
    println!("{}", daemon_call(&request, socket)?);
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
    // `paths { data }` in config.kdl overrides the platform default; empty/absent falls through.
    if let Ok(cfg) = load_config()
        && let Some(dir) = cfg
            .pointer("/paths/data")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let path = if let Some(rest) = dir.strip_prefix("~/") {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or("paths.data uses ~ but HOME is not set")?;
            home.join(rest)
        } else {
            PathBuf::from(dir)
        };
        return Ok(path);
    }
    platform().data_dir()
}

fn load_config() -> Result<Value, String> {
    let user = config::user_config_path();
    config::load_embedded(DEFAULT_CONFIG, user.as_deref())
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
///
/// Unix-only: Windows has no fork/exec and no descriptor inheritance of this kind — helpers are
/// spawned through CEF with explicit handle lists (see docs/WINDOWS.md).
#[cfg(unix)]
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

#[cfg(not(unix))]
fn seal_store_fds(_dir: &std::path::Path) {}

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
                return Err(format!(
                    "{e} (the daemon on {} refused: {status})",
                    socket.display()
                ));
            }
            println!("  held by the daemon on {}", socket.display());
            println!(
                "{} live pages, ctx {:?}",
                status
                    .get("open_pages")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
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
    {
        let (label, path) = ("user", config::user_config_path());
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

/// The optional loopback HTTP port from the merged config (`server { port N }`, or `"off"`).
fn http_port(cfg: &Value) -> Option<u16> {
    match cfg.get("server").and_then(|s| s.get("port")) {
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0),
        _ => None,
    }
}

fn run(socket: Option<&Path>) -> Result<(), String> {
    let cfg = load_config()?;
    let http = http_port(&cfg);
    let path = client::socket_path(&cfg, socket)?;
    // One daemon per data directory, enforced by the OS rather than by a socket's existence: the
    // lock is taken before the socket is bound, so two `skiffd run` racing for the same store cannot
    // both win and interleave writes.
    let _lock = platform().lock_singleton(&data_dir()?)?;
    let inventory = Inventory::new();
    let verbs = Arc::new(Mutex::new(
        Verbs::new(open_store()?, cfg, data_dir()?)
            .with_inventory(Arc::clone(&inventory))
            .with_socket(path.clone()),
    ));
    // One url is one row per context: a store written before that rule can hold duplicate rows
    // (the old pinned-only open door and in-tab navigation could mint them). Merge them before
    // any window reads the list.
    if let Ok(mut v) = verbs.lock() {
        let answer = v.dispatch(r#"{"verb":"/dedupe_urls"}"#);
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&answer)
            && let Some(merged) = value
                .get("merged")
                .and_then(serde_json::Value::as_array)
            && !merged.is_empty()
        {
            println!("pages: merged {} duplicate url group(s)", merged.len());
        }
    }
    // `/exec_js` runs in a live page, not in the store's dispatcher: read/write pages may call back
    // into the daemon while evaluating, so the carrier answers it before taking `Verbs`' lock.
    let exec_js: Option<skiffd::exec::ExecJs> =
        Some(skiffd::exec::closure(skiffd::exec::browser_socket(&path)));
    // The extension host: declared guests are spawned and fed events from their own cursor; the
    // handle stays alive for the daemon's lifetime. Inductive host is Unix-only today.
    #[cfg(unix)]
    let _host = match skiffd::host::HostHandle::start(Arc::clone(&verbs)) {
        Ok(host) => {
            println!("host: {} extension(s) declared", host.decl_count());
            Some(host)
        }
        Err(e) => {
            eprintln!("host: disabled ({e})");
            None
        }
    };
    // The navigation gate: one closure over the extension host, shared by both carriers. Without a
    // host (or on non-Unix builds) it is absent and `/before_navigate` answers allow (fail-open).
    let gate: Option<skiffd::gate::NavigateGate> = {
        #[cfg(unix)]
        {
            _host.as_ref().map(|host| {
                let host = Arc::clone(host);
                let f = move |url: &str, ctx: &str| -> String {
                    let (verdict, by) = host.before_navigate(url, ctx);
                    match verdict {
                        skiffd::host::Verdict::Allow => {
                            json!({ "ok": true, "verdict": "allow", "url": url }).to_string()
                        }
                        skiffd::host::Verdict::Deny => json!({
                            "ok": true,
                            "verdict": "deny",
                            "blocked": true,
                            "url": url,
                            "by": by,
                        })
                        .to_string(),
                        skiffd::host::Verdict::Redirect(to) => json!({
                            "ok": true,
                            "verdict": "redirect",
                            "url": url,
                            "to": to,
                            "by": by,
                        })
                        .to_string(),
                    }
                };
                Arc::new(f) as skiffd::gate::NavigateGate
            })
        }
        #[cfg(not(unix))]
        {
            None
        }
    };
    // `/fill_password` is the ask face of the same host: the 15 s wait cannot run under the store
    // lock, and a guest answering it may call `host:invoke`. Both carriers call this closure
    // before acquiring `Verbs`.
    let fill_password: Option<skiffd::fill::FillPassword> = {
        #[cfg(unix)]
        {
            _host.as_ref().map(|host| {
                let host = Arc::clone(host);
                let f: skiffd::fill::FillPassword =
                    Arc::new(move |req: &Value| match host.fill_password(req) {
                        Ok(value) => value.to_string(),
                        Err(e) => json!({ "ok": false, "err": e }).to_string(),
                    });
                f
            })
        }
        #[cfg(not(unix))]
        {
            None
        }
    };
    // Bind after the lock: a stale endpoint is removed by `Listener::bind` only when nobody answers
    // on it, and an endpoint that answers is the running daemon this lock already ruled out.
    let listener = match Listener::bind(&path) {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(format!("{} is already serving", path.display()));
        }
        Err(e) => return Err(format!("bind {}: {e}", path.display())),
    };
    // This process is the store's only writer, and saying which store it holds is the same one line
    // `check` opens with: a `SKIFF_HOME` in the launching shell decides it, and a window's data looks
    // lost when it is in fact in another directory.
    println!("skiffd listening on {}", path.display());
    println!("store: {}", data_dir()?.join("store").display());
    // The loopback HTTP/JSON listener (ADR-0004) is optional and never on the critical path: an
    // occupied port or `server { port "off" }` leaves the socket carrier alone.
    if let Some(port) = http {
        match skiffd::http::spawn(
            port,
            Arc::clone(&verbs),
            gate.clone(),
            exec_js.clone(),
            fill_password.clone(),
        ) {
            Ok(bound) => println!(
                "http: http://127.0.0.1:{bound}/ (verbs as POST /<verb>, events at WS /events)"
            ),
            Err(e) => eprintln!("http: disabled ({e})"),
        }
    }
    // Feed subscriptions refresh on a 30-minute cadence; the tick checks every minute and only
    // fetches feeds whose last attempt is old enough, then pushes one delta.
    {
        let feed_verbs = Arc::clone(&verbs);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                match feed_verbs.lock() {
                    Ok(mut verbs) => verbs.refresh_feeds_due(),
                    Err(_) => break,
                }
            }
        });
    }
    // One thread per connection, because the connections are not alike: a CLI call is one line in and
    // one line out, while a window's registration stays open for as long as the window lives. Serving
    // them in order would let one open registration hold the socket every other caller needs.
    loop {
        let mut s = listener.accept().map_err(|e| e.to_string())?;
        let verbs = Arc::clone(&verbs);
        let inventory = Arc::clone(&inventory);
        let gate = gate.clone();
        let exec_js = exec_js.clone();
        let fill_password = fill_password.clone();
        std::thread::spawn(move || {
            let _ = serve(
                &mut s,
                &verbs,
                &inventory,
                gate.as_ref(),
                exec_js.as_ref(),
                fill_password.as_ref(),
            );
        });
    }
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
fn serve(
    s: &mut Stream,
    verbs: &Mutex<Verbs>,
    inventory: &Arc<Inventory>,
    gate: Option<&skiffd::gate::NavigateGate>,
    exec_js: Option<&skiffd::exec::ExecJs>,
    fill_password: Option<&skiffd::fill::FillPassword>,
) -> Result<(), String> {
    let reader = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    let mut lines = Lines { reader };
    let Some(first) = lines.next()? else {
        return Ok(());
    };
    if let Some(pid) = register_pid(&first) {
        return registered(s, lines, verbs, inventory, pid);
    }
    // `/exec_js` runs in the browser process and can take seconds; answer it before the store lock
    // so a page's evaluation calling back into the daemon cannot deadlock on it.
    if let Some(answer) = skiffd::exec::answer(&first, exec_js) {
        let mut text = answer;
        text.push('\n');
        return s.write_all(text.as_bytes()).map_err(|e| e.to_string());
    }
    // `/fill_password` waits up to 15 s for a guest answer; keep it off the store lock and the UI
    // thread for the same reason as `/before_navigate` (the guest can call `host:invoke` back).
    if let Some(answer) = skiffd::fill::answer(&first, fill_password) {
        let mut text = answer;
        text.push('\n');
        return s.write_all(text.as_bytes()).map_err(|e| e.to_string());
    }
    if let Some(answer) = skiffd::gate::answer(&first, gate) {
        let mut text = answer;
        text.push('\n');
        return s.write_all(text.as_bytes()).map_err(|e| e.to_string());
    }
    let mut text = verbs.lock().map_err(|e| e.to_string())?.dispatch(&first);
    text.push('\n');
    s.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Line-oriented reading over a connection: `None` is the peer closing, which is the only "gone" a
/// socket can report without a timeout.
struct Lines {
    reader: BufReader<Stream>,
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
    Some(value.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32)
}

/// A registered window's channel: reports in, frames out, and the end of the connection is the
/// end of the registration.
fn registered(
    s: &mut Stream,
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
                let instance = value.get("instance").and_then(Value::as_u64).unwrap_or(0) as u32;
                let active_page = value
                    .get("active_page")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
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
                inventory.update(id, pages, console, instance, active_page);
                reply(r#"{"ok":true}"#)?;
            }
            "/window_unregister" => {
                reply(r#"{"ok":true}"#)?;
                return Ok(());
            }
            // Anything else on this connection is an ordinary verb — a window that reaches the store
            // through this process rather than holding it does exactly this.
            _ => {
                let mut text = verbs.lock().map_err(|e| e.to_string())?.dispatch(&line);
                text.push('\n');
                reply(text.trim_end())?;
            }
        }
    }
}
