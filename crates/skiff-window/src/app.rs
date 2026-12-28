//! The window: CEF Views owns the OS window, skiff owns what is inside it.
//!
//! The browser may only exist once CEF's browser process is up; asking earlier traps inside libcef. The
//! moment is expressed as a task posted to `ThreadId::UI` (see [`open`]) rather than as an `App` with
//! `on_context_initialized`: the UI thread runs tasks only after initialisation, which is the same
//! moment with one fewer object to own. A `BrowserView` holds the browser, a `Window` (created by
//! `window_create_top_level`) holds the view, and the window is frameless because that is the point
//! (ADR-0001: the page is the chrome).
//!
//! Which also retires an earlier idea: no winit. CEF Views already creates real OS windows, and a
//! window we do not have to hand a handle to is a window CEF can own end to end.
//!
//! A window holds a **strip** of tabs, and a tab is one browser view: the console is a tab among
//! them, because the console is a page (ADR-0006). Switching is `set_visible` — every tab keeps its
//! browser alive and its scroll position, which is the whole difference between a tab and a reload.
//! `z` closes the tab; the last one closing closes the window; the process ends with the last window.
//!
//! Every window is a **window instance**: one OS window and its own strip. One instance is `main`
//! (number 0, the default opener), the rest are `sidecar N` (numbered from 1). Layout belongs to the
//! window manager; a tile is simply another instance the WM places. **One process holds all of them.**
//! A second window is not a second browser process: it is a request (`/window_open`) over the control
//! socket in [`crate::host`], answered here on the UI thread. That is what one profile buys — every
//! window of this process shares one cookie jar, one login, one `localStorage` — and it is also the
//! only shape CEF has: chromium's `ProcessSingleton` refuses a second process on the same profile,
//! which is what the `cef-cache/w<pid>` workaround used to be for.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use cef::*;
use serde_json::{Value, json};

use crate::panel;
use crate::{Registry, Sink};

/// Key flags as CEF defines them (`cef_event_flags_t`); the binding exposes no enum for these.
const SHIFT_DOWN: u32 = 1 << 1;
const CONTROL_DOWN: u32 = 1 << 2;
const ALT_DOWN: u32 = 1 << 3;

/// Windows alive in this process. The last one closing ends the message loop.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// How many windows this process is showing. `/host_status` answers it, and it is the number that makes
/// "one browser process, many windows" checkable from outside (`ps` shows the pid, this shows the count).
pub fn live_windows() -> usize {
    LIVE.load(Ordering::SeqCst)
}

/// Percent-encode a filesystem path into a `file://` URL (keeping `/`, unreserved characters and
/// encoding spaces/non-ASCII/`?`/`#` as UTF-8 bytes).
fn file_url_of(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::from("file://");
    for &byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Resolve a local path (`~/…`, absolute, or relative to the browser process's cwd) to an existing
/// file. The browser process owns `$HOME`, so the page asks it rather than guessing.
fn local_file_path(raw: &str) -> Result<std::path::PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("empty path".into());
    }
    let expanded = if raw == "~" {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("HOME is not set")?
    } else if let Some(rest) = raw.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("HOME is not set")?
            .join(rest)
    } else if raw.starts_with('~') {
        return Err(format!("~user paths are not expanded: {raw}"));
    } else {
        std::path::PathBuf::from(raw)
    };
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot read cwd: {e}"))?
            .join(expanded)
    };
    let path = absolute
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", absolute.display()))?;
    if !path.is_file() {
        return Err(format!("not a file: {}", path.display()));
    }
    Ok(path)
}

/// The `/resolve_path` verb: turn a user-typed local path into a `file://` URL, or say why not.
pub fn resolve_path_verb(raw: &str) -> String {
    match local_file_path(raw) {
        Ok(path) => json!({
            "ok": true,
            "url": file_url_of(&path),
            "path": path.display().to_string(),
        })
        .to_string(),
        Err(err) => json!({ "ok": false, "err": err }).to_string(),
    }
}

/// Resolve a path-like url at the window boundary (`/tab_open`, `/window_open`, `/open_in`) while
/// leaving real urls untouched. Non-existing path-like input passes through as before.
pub fn resolve_url_if_local(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty()
        || text.contains("://")
        || text.starts_with("about:")
        || text.starts_with("data:")
        || text.starts_with("skiff:")
    {
        return raw.to_string();
    }
    let pathish = text.starts_with('/')
        || text.starts_with('~')
        || text.starts_with("./")
        || text.starts_with("../");
    if !pathish {
        return raw.to_string();
    }
    match local_file_path(text) {
        Ok(path) => file_url_of(&path),
        Err(_) => raw.to_string(),
    }
}

/// Ask the daemon for one page row.
fn daemon_page(page_id: u64) -> Option<serde_json::Value> {
    let request = json!({ "verb": "/page_get", "page_id": page_id }).to_string();
    let answer = crate::ipc::daemon(&request);
    serde_json::from_str::<serde_json::Value>(&answer)
        .ok()
        .and_then(|value| value.get("page").cloned())
}

/// The url a tab should load for a row or link: the reader shell for a document, the feed shell
/// for a feed source page, the captured markdown reader for a page that has one, else the address
/// itself (ADR-0012, ADR-0013).
fn view_url_for(url: &str, page_id: u64) -> String {
    if page_id != 0
        && daemon_page(page_id)
            .and_then(|page| {
                page.get("kind")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
            .as_deref()
            == Some("rss")
    {
        return crate::feed::view_url(page_id);
    }
    // A web page captured once opens its markdown the next time: the page dir's index.md is a
    // local markdown document whose url stays the page's address (so the row is the same).
    if (url.starts_with("http://") || url.starts_with("https://"))
        && !crate::reader::is_document_url(url)
        && let Some(answer) = daemon_md_info(page_id, url)
    {
        return crate::reader::open_page_md(
            answer.page_id,
            url,
            std::path::Path::new(&answer.path),
            &answer.title,
        );
    }
    crate::reader::capture_url(url)
}

struct MdInfo {
    page_id: u64,
    path: String,
    title: String,
}

/// `/page_md_info`: the daemon's answer when the page (or the row at `url`) has captured markdown.
fn daemon_md_info(page_id: u64, url: &str) -> Option<MdInfo> {
    let request = json!({ "verb": "/page_md_info", "page_id": page_id, "url": url }).to_string();
    let answer = crate::ipc::daemon(&request);
    let value: serde_json::Value = serde_json::from_str(&answer).ok()?;
    if value.get("md").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let path = value.get("path").and_then(serde_json::Value::as_str)?;
    if path.is_empty() {
        return None;
    }
    Some(MdInfo {
        page_id: value
            .get("page_id")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        path: path.to_string(),
        title: value
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

/// The feed address behind a `skiff://feed/?page=<id>` view, used to keep the page row's identity
/// and session hold on the real feed url.
fn feed_url_of_view(url: &str) -> Option<String> {
    let page_id = crate::feed::page_id_of_view(url)?;
    daemon_page(page_id).and_then(|page| {
        page.get("url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    })
}

/// A page session is open (hints up, or the omnibar focused): the keys skiff would otherwise take
/// (`s`, `d`, `e`) belong to the page until the page says the session ended. Cleared by `/session_done`,
/// by a load, or by the next session.
///
/// Tracked per browser (CEF's browser identifier), not one global flag: hiding a tab with the index
/// (or opening the omnibar on the console) must not keep the keys from another tab forever.
static SESSION_OPEN: Mutex<Option<std::collections::HashMap<i32, bool>>> = Mutex::new(None);

/// Whether the page's session script has reported that its UI actually exists (`/session_ready`).
/// A start that never acks is cleared by [`SessionWatchdog`], so a missing or throwing page script
/// can never leave the keyboard claimed for the life of the page.
static SESSION_ACK: Mutex<Option<std::collections::HashMap<i32, bool>>> = Mutex::new(None);

/// Rail geometry taken from the last merged config the browser received (`/config` at boot,
/// `/config_changed` after a write). The config is pushed here; keep the derived strip fields so the
/// pushed snapshot and `/rail_state` stay local.
static RAIL_GEOMETRY: Mutex<Option<serde_json::Map<String, Value>>> = Mutex::new(None);

/// How long a typed window-instance digit waits for its hint key (`hintPrefixTimeout` in config,
/// default 3500 ms). The status bar has its own copy for painting; the browser must apply the same
/// deadline so a long-looking chip never outlives the prefix it advertises.
static PREFIX_TIMEOUT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(3500);

fn prefix_wait() -> std::time::Duration {
    std::time::Duration::from_millis(PREFIX_TIMEOUT_MS.load(std::sync::atomic::Ordering::Relaxed))
}

/// How long a key sequence prefix (`y`) waits for its second key (`sequence { timeout }`, default
/// 1200 ms). The page menu is told the same deadline so it hides when the browser stops waiting.
static SEQUENCE_TIMEOUT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1200);

fn sequence_wait() -> std::time::Duration {
    std::time::Duration::from_millis(
        SEQUENCE_TIMEOUT_MS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// The focused element takes text (`/editable`, reported by `editable.js`): the page keeps the keys, so
/// `d` types instead of scrolling. Kept per browser for the same reason as `SESSION_OPEN`: a focused
/// console filter or an input left behind in a hidden tab is not this page's focus.
static EDITABLE: Mutex<Option<std::collections::HashMap<i32, bool>>> = Mutex::new(None);

fn flag(map: &Mutex<Option<std::collections::HashMap<i32, bool>>>, browser: i32) -> bool {
    map.lock()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|m| m.get(&browser).copied()))
        .unwrap_or(false)
}

fn set_flag(map: &Mutex<Option<std::collections::HashMap<i32, bool>>>, browser: i32, value: bool) {
    if let Ok(mut guard) = map.lock() {
        guard
            .get_or_insert_with(std::collections::HashMap::new)
            .insert(browser, value);
    }
}

fn session_open(browser: i32) -> bool {
    flag(&SESSION_OPEN, browser)
}

fn set_session_open(browser: i32, value: bool) {
    set_flag(&SESSION_OPEN, browser, value);
}

fn session_acked(browser: i32) -> bool {
    flag(&SESSION_ACK, browser)
}

/// The page's session script (hint, omnibar, help) really drew its UI. Cancels the start watchdog.
pub fn session_ready(browser: i32) {
    set_flag(&SESSION_ACK, browser, true);
}

/// Claim a browser's keys and arm the watchdog; the page's `/session_ready` disarms it. Any later
/// failure path that forgets `/session_done` still cannot trap the keyboard past the deadline.
fn begin_session(browser: i32) {
    set_session_open(browser, true);
    set_flag(&SESSION_ACK, browser, false);
    let mut task = SessionWatchdog::new(browser);
    post_delayed_task(ThreadId::UI, Some(&mut task), SESSION_START_GRACE_MS);
}

/// How long a session start has to reach the page and report back. A page executing a normal start
/// runs it synchronously in the same task the JS was posted to, so this is only a failure fence.
const SESSION_START_GRACE_MS: i64 = 1500;

wrap_task! {
    struct SessionWatchdog {
        browser: i32,
    }

    impl Task {
        fn execute(&self) {
            if session_open(self.browser) && !session_acked(self.browser) {
                set_session_open(self.browser, false);
                crate::trace(&format!(
                    "session watchdog cleared browser {} after a start that never became ready",
                    self.browser
                ));
            }
        }
    }
}

fn editable(browser: i32) -> bool {
    flag(&EDITABLE, browser)
}

fn set_editable_flag(browser: i32, value: bool) -> bool {
    set_flag(&EDITABLE, browser, value);
    value
}

// Effective keymap overrides from config `keybindings`, installed at browser start and on every
// `/config_changed` push. `None` means "not installed yet": the pure default table answers.
type Keymap = Vec<((u8, bool), &'static str)>;

thread_local! {
    static KEYMAP: RefCell<Option<Keymap>> = const { RefCell::new(None) };
}

// Ad filters (store AdRule rows + `<config>/adblock.txt`), compiled and replaced whenever the daemon
// pushes `/adblock_changed`. Read on CEF's IO thread (resource requests) and written on the UI thread
// (startup / push), so the rules live behind a process-wide Mutex rather than a thread-local.
static ADBLOCK: Mutex<Option<crate::adblock::Rules>> = Mutex::new(None);

/// Replace the active ad-filter set. Called at browser start (from `/adblock_list`) and whenever the
/// daemon pushes new rules.
pub fn set_adblock_rules(filters: Vec<String>) {
    let rules = crate::adblock::Rules::parse(&filters);
    crate::trace(&format!("adblock: {} rule(s) active", rules.len()));
    if let Ok(mut slot) = ADBLOCK.lock() {
        *slot = Some(rules);
    }
}

/// Fetch the effective rule list from the daemon once, at browser start: enabled `AdRule` rows first,
/// then the hand-written `adblock.txt` lines. A missing daemon or malformed answer leaves the empty
/// set (fail-open), which is the same default every other carrier has.
pub fn load_adblock() {
    let answer = crate::ipc::daemon(r#"{"verb":"/adblock_list"}"#);
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return;
    };
    let mut filters: Vec<String> = Vec::new();
    if let Some(rules) = value.get("rules").and_then(Value::as_array) {
        for rule in rules {
            let enabled = rule.get("enabled").and_then(Value::as_u64).unwrap_or(1) != 0;
            if enabled && let Some(filter) = rule.get("filter").and_then(Value::as_str) {
                filters.push(filter.to_string());
            }
        }
    }
    if let Some(file) = value.get("file").and_then(Value::as_array) {
        for filter in file {
            if let Some(text) = filter.as_str() {
                filters.push(text.to_string());
            }
        }
    }
    set_adblock_rules(filters);
}

/// Does the active rule set block `url` as `resource_type`?
fn adblock_blocks(url: &str, resource_type: &str) -> bool {
    let Ok(slot) = ADBLOCK.lock() else {
        return false;
    };
    slot.as_ref()
        .is_some_and(|rules| rules.blocks(url, resource_type))
}

/// The console's address. It is a page like any other, so it is also an ordinary tab.
pub const CONSOLE: &str = "skiff://panel/";

/// The one call that tells the rest of a page's chrome to redraw itself. The rail is not here: its
/// complete state is pushed inline by `Strip::notify`, so it never asks the browser process for it.
const CHROME_POKE: &str = "window.__skiff_scroll_poke && window.__skiff_scroll_poke(); \
     window.__skiff_hint_poke && window.__skiff_hint_poke(); \
     window.__skiff_omnibar_poke && window.__skiff_omnibar_poke(); \
     window.__skiff_help_poke && window.__skiff_help_poke(); \
     window.__skiff_statusbar_poke && window.__skiff_statusbar_poke()";

/// The console must not open with its filter box holding the keyboard: switching to a tab makes CEF
/// restore focus to the control that had it, and a reader who pressed `a` meant "show the index",
/// not "start typing". Blur after the focus pass has settled, so the view's own `set_focus` cannot
/// put the caret back.
const CONSOLE_BLUR: &str = "setTimeout(() => { const el = document.activeElement; \
     if (el && el !== document.body && el.blur) el.blur(); }, 0)";

/// Pages are laid out 1:1 with device pixels, the way mudra's chromium does on this 1.75x display. One
/// switch, one place: the effective factor reaches the renderers from CEF, not from a second copy here.
const SWITCH_SCALE: &str = "force-device-scale-factor";
const SCALE_LOCKED: &str = "1";

/// Every window's own handle, shared between its client (title) and its delegate (creation/destruction).
type WindowSlot = Rc<RefCell<Option<Window>>>;

thread_local! {
    /// Every strip in this process. A keypress arrives with a browser, and the browser finds its strip
    /// here — which is also how `Alt+a` knows which window to put the console in.
    static STRIPS: RefCell<Vec<Rc<Strip>>> = const { RefCell::new(Vec::new()) };

    /// The colour each page says it is, by browser id. The rail reads it; the page writes it (the
    /// browser process cannot see pixels, so the page is the only thing that can look at itself).
    static COLOURS: RefCell<std::collections::HashMap<i32, String>> =
        RefCell::new(std::collections::HashMap::new());

    /// What the console says its own surfaces are, by browser id: the parts and the current one.
    ///
    /// A page cannot be asked — every page's scripts run in their own renderer — so the console
    /// publishes the list over the verb channel and the browser process keeps the copy. That copy is
    /// what lets the rail draw the console's interior from *any* page: an index holding nine surfaces
    /// must read as nine colours in every tab's strip, not only while it is the tab on screen.
    static SECTIONS: RefCell<std::collections::HashMap<i32, (Vec<Value>, String)>> =
        RefCell::new(std::collections::HashMap::new());

    /// When each browser last pressed a sequence prefix (`y`), while it waits for the second key.
    /// Per browser like the session flags: switching tabs must not let page A's pending `y` consume
    /// a key meant for page B. The wait is finite, so an old entry is rejected by age, never reused.
    static SEQUENCE_AT: RefCell<std::collections::HashMap<i32, std::time::Instant>> =
        RefCell::new(std::collections::HashMap::new());

    /// A destination digit waiting for the `s` that starts a hint session into that window instance.
    /// A prefix, not a mode: any other key drops it and acts normally, and the wait is finite.
    static DIGIT_PREFIX: Cell<Option<(u32, std::time::Instant)>> = const { Cell::new(None) };

    /// Pages by recency of viewing, most recent first — the order `p` lists live pages in and
    /// `x`/`c` (with `Alt+j`/`Alt+k`) walk. Every page becoming the visible pane touches it through
    /// `set_active`; the console (page id 0) is never in it.
    static RECENT: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };

    /// Pages closed by the reader, in close order (oldest first; `pop` restores in reverse).
    /// `(page_id, url)`; keeps a bounded recent window for capital `X`.
    static CLOSED: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };

    /// True only while an `x`/`c` step is showing the tab it picked. A step must not promote the
    /// page it lands on to the head of `RECENT`: with a stable order the next press walks on to the
    /// next older tab instead of bouncing between the last two.
    static STEPPING: Cell<bool> = const { Cell::new(false) };

    /// The next hold-slot id for a window instance's session record (never reused).
    static NEXT_HOLD: Cell<u64> = const { Cell::new(1) };
}

/// A second owned reference to a CEF browser (the collector keeps the browser it created).
#[allow(unsafe_code)]
pub fn retain_browser(browser: &Browser) -> Option<Browser> {
    let raw = ImplBrowser::get_raw(browser);
    // SAFETY: `raw` is live for at least the duration of the callback that handed it over.
    unsafe { cef::rc::Rc::add_ref(&*raw) };
    Some(cef::rc::ConvertReturnValue::wrap_result(raw))
}

/// A second owned reference to a CEF window.
///
/// Callbacks hand refcounted objects over as borrowed `Option<&mut Window>`, and a handler that
/// outlives the callback needs a reference it owns. `wrap_result` alone would alias the borrow without
/// counting it, so the count is bumped first and the wrapper takes that one.
#[allow(unsafe_code)]
fn retain(window: &Window) -> Window {
    let raw = ImplWindow::get_raw(window);
    // SAFETY: `raw` is a live CEF window for at least the duration of the callback that handed it over.
    unsafe { cef::rc::Rc::add_ref(&*raw) }
    cef::rc::ConvertReturnValue::wrap_result(raw)
}

// ================= the strip =================

/// Where a pane's browser id is written, shared between the pane and the client that learns it.
///
/// A plain `Rc<Cell<..>>` because the two halves are made at different times: the client goes to
/// `browser_view_create`, the browser it is handed arrives later in `on_after_created`, and the pane is
/// using it for lookups from the moment it exists.
type PaneId = Rc<Cell<i32>>;

/// One pane: a view (which owns a browser) and the address it was opened with.
///
/// The address is kept because "is the console in this strip" has to be answerable without asking the
/// browser, and because a pane created in the background is never loaded by the code that made it.
struct Pane {
    view: BrowserView,
    url: String,
    /// The target id (`w<Browser::identifier()>`) of the page whose tab opened this one, `""` when no
    /// opener (a restored tab, a CLI open). Reported as `opener_id` on `/page_open` so the store can
    /// backfill the child's `parent_id` once, the same contract mudra's CDP openerId fulfilled.
    opener_id: String,
    /// The title the page last announced. The rail shows it on hover, and asking the browser for it
    /// would be a round trip into a renderer for a string we were already told.
    title: RefCell<String>,
    /// The address whose load failed, while the pane is showing our error page. `reload` re-navigates
    /// to this instead of reloading the `data:` error document, and a successful other navigation
    /// clears it.
    failed_url: RefCell<Option<String>>,
    /// The last non-error main-frame address this pane began loading; `reload` falls back to it.
    last_url: RefCell<String>,
    /// This pane is showing our `data:text/html` error document, not the pinned page it replaced.
    error_page: Cell<bool>,
    /// The store row this browser is showing, learned from the `/page_open` this window reported (0
    /// until the report lands). It is what the daemon names a page by, so the window must know it in
    /// order to say what it holds — and when the daemon says "focus page 12", it is a lookup by this.
    page_id: Cell<u64>,
    /// This browser is being closed by capital `Z`: its `/page_close` reports `mark_read:false`.
    /// Lowercase `z`/`:q`/the index square leave it false, so their close marks the row read.
    close_unread: Cell<bool>,
    /// CEF's name for this pane's browser, written the moment that browser exists.
    ///
    /// A strip finds its tabs by browser id, and `on_before_close` is the one moment the lookup must work
    /// while `view.browser()` no longer does: CEF answers `None` there because the browser is already
    /// being destroyed. Asking the view at the moment of the close is therefore too late — one `z` on a
    /// two-tab window found no tab, the strip kept a dead pane, and the window went with the page. So the
    /// id travels with the browser from its creation: `browser_view_create` is asynchronous and hands the
    /// browser to the client's `on_after_created` (where the view still has none), and that is where the
    /// slot is filled. Nothing reads the view to learn it — a fact that is only available while the thing
    /// it describes is alive is not a fact a close can use.
    id: PaneId,
}

impl Pane {
    fn new(view: BrowserView, url: &str, id: PaneId, page_id: u64, opener_id: String) -> Self {
        Pane {
            view,
            url: url.to_string(),
            opener_id,
            title: RefCell::new(String::new()),
            failed_url: RefCell::new(None),
            last_url: RefCell::new(String::new()),
            error_page: Cell::new(false),
            page_id: Cell::new(page_id),
            close_unread: Cell::new(false),
            id,
        }
    }

    fn browser(&self) -> Option<Browser> {
        self.view.browser()
    }

    /// Whether this pane's browser is `id`. An unwritten slot (0) is no browser yet, never a match: CEF
    /// numbers browsers from 1, so 0 cannot name one.
    fn has(&self, id: i32) -> bool {
        let mine = self.id.get();
        mine != 0 && mine == id
    }
}

/// One tab: a browser view and the address it was opened with.
///
/// The address is kept because "is the console in this strip" has to be answerable without asking the
/// browser, and because a tab created in the background is never loaded by the code that made it.
struct Tab {
    pane: Pane,
}

impl Tab {
    fn new(view: BrowserView, url: &str, id: PaneId, page_id: u64, opener_id: String) -> Self {
        Tab {
            pane: Pane::new(view, url, id, page_id, opener_id),
        }
    }

    fn pane(&self) -> &Pane {
        &self.pane
    }

    fn url(&self) -> &str {
        &self.pane.url
    }

    fn browser(&self) -> Option<Browser> {
        self.pane.browser()
    }

    fn holds(&self, id: i32) -> bool {
        self.pane.has(id)
    }
}

/// One window's tabs, in strip order. `active` is the index that is visible.
///
/// `instance` is the window's identity: `0` = main, `N` = sidecar N. It lives in a shared `Cell`
/// because the title handler only holds the window slot and must read the number after a promotion.
pub struct Strip {
    window: WindowSlot,
    tabs: RefCell<Vec<Tab>>,
    active: Cell<usize>,
    /// Whether the compositor currently has this OS window focused (CEF's activation callback).
    /// Read when deciding whether a page that finished loading may claim the active mark: a page
    /// loading in a window the reader is not looking at must not take it from the one they are.
    focused: Cell<bool>,
    /// The name this window registered under (`w1`, `w2`, …). `None` until CEF has made the OS window:
    /// a strip is a data structure before it is a window, and the daemon routes to windows that exist.
    registration: RefCell<Option<String>>,
    /// `0` = main, `N` = sidecar N.
    instance: Rc<Cell<u32>>,
    /// The last page this window showed on screen. Switching to the console tab does not clear it:
    /// the index is read *from* the console while the page it names is still the last one on screen.
    active_page: Cell<u64>,
    /// The window's slot in the session hold, fixed for the window's life.
    hold: u64,
}

impl Strip {
    /// The page this window is showing, or `0` when its visible tab is the console (or has no row yet).
    fn visible_page(&self) -> u64 {
        let tabs = self.tabs.borrow();
        tabs.get(self.active.get())
            .map(|tab| tab.pane().page_id.get())
            .unwrap_or(0)
    }

    /// Tell the process what page is active, when this window's visible pane is a page.
    ///
    /// The console's visible tab is not a page, so switching to it keeps whatever was active before:
    /// the index must still mark the page the reader came from.
    fn report_active(&self) {
        let id = self.visible_page();
        if id != 0 {
            self.set_active(id);
        }
    }

    /// Record `id` as this window's active page (and move it to the head of the process's recency),
    /// pushing it to the console tab of *this* window when it changed.
    pub fn set_active(&self, id: u64) {
        if id != 0 && !STEPPING.get() {
            RECENT.with(|recent| {
                let mut recent = recent.borrow_mut();
                recent.retain(|&r| r != id);
                recent.insert(0, id);
                recent.truncate(64);
            });
        }
        if self.active_page.get() == id {
            return;
        }
        self.active_page.set(id);
        let code = format!("window.__skiff_set_active && window.__skiff_set_active({id})");
        with_console_of(self, &code);
        // The index marks every window's current page, not only the console's own window, so the
        // active id rides the inventory report too.
        self.publish();
    }

    /// The tab that holds this browser.
    fn index_of(&self, browser: &Browser) -> Option<usize> {
        let id = browser.identifier();
        self.tabs.borrow().iter().position(|tab| tab.holds(id))
    }

    /// Nothing but the chosen tab is visible. A hidden tab keeps its browser, its history and its
    /// scroll position — that is the point of a tab.
    fn show(&self, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        // Mark the target active before the push: the snapshot handed to the tab while it is
        // still hidden must already carry the new active mark, so its first visible frame is
        // current instead of flashing the previous tab's highlight.
        self.active.set(index);
        self.push_chrome_to(index);
        let tabs = self.tabs.borrow();
        for (i, tab) in tabs.iter().enumerate() {
            let view = View::from(&tab.pane.view);
            view.set_visible(i32::from(i == index));
        }
        let console = tabs[index].url().starts_with(CONSOLE);
        let page_title = tabs[index].pane.title.borrow().clone();
        drop(tabs);
        // The window title names the visible tab's page (ADR-0011: instance + page). Switching tabs
        // must update it even when the newly shown tab has no fresh title event coming, so the
        // compositor-side identity the raise seam matches on stays true.
        if let Some(window) = self.window.borrow().as_ref() {
            let line = CefString::from(window_title(&page_title, self.instance.get()).as_str());
            window.set_title(Some(&line));
        }
        self.report_active();
        if let Some(browser) = self.tabs.borrow()[index].browser() {
            if console && let Some(frame) = browser.main_frame() {
                let code = CefString::from(CONSOLE_BLUR);
                frame.execute_java_script(Some(&code), None, 0);
                // The console's active row is pushed on every page change, but a hidden tab may
                // miss pushes; showing it is the moment to hand it the current mark (and poke
                // the scroll/return hook) so the highlight can never stay on the previous page.
                let active = self.active_page.get();
                let sync = format!(
                    "window.__skiff_set_active && window.__skiff_set_active({active}); \
                         window.dispatchEvent(new Event('skiff-console-shown'))"
                );
                frame.execute_java_script(Some(&CefString::from(sync.as_str())), None, 0);
            }
            if let Some(host) = browser.host() {
                host.set_focus(1);
            }
        }
        self.notify();
    }

    /// Push the one rail snapshot to the tabs that are actually being looked at: the visible tab
    /// first, then the console/index tab. Hidden tabs are lazy — `show` pushes their snapshot
    /// before they become visible — so a change never fans out a full snapshot to every renderer.
    /// Each tab draws its own DOM copy, but the state belongs to this strip and arrives whole in
    /// the same script call (no `/rail_state` round trip); `rail.js` only applies it and updates
    /// its chip nodes in place, rebuilding the list only when its structure changes.
    fn notify(&self) {
        let indices = {
            let tabs = self.tabs.borrow();
            let mut out = Vec::with_capacity(2);
            let active = self.active.get();
            if active < tabs.len() {
                out.push(active);
            }
            if let Some(console) = tabs.iter().position(|tab| tab.url().starts_with(CONSOLE))
                && console != active
            {
                out.push(console);
            }
            out
        };
        for index in indices {
            self.push_chrome_to(index);
        }
    }

    /// Hand one tab its strip's complete rail snapshot and the rest of the chrome poke. The target
    /// is named explicitly so `show` can update it before making a hidden tab visible.
    fn push_chrome_to(&self, index: usize) {
        let frame = self
            .tabs
            .borrow()
            .get(index)
            .and_then(|tab| tab.pane.browser())
            .and_then(|browser| browser.main_frame());
        let Some(frame) = frame else { return };
        let script = rail_apply_script(self);
        let rail = CefString::from(script.as_str());
        let poke = CefString::from(CHROME_POKE);
        frame.execute_java_script(Some(&rail), None, 0);
        frame.execute_java_script(Some(&poke), None, 0);
    }

    /// A new tab, added to the window if the window exists yet. Returns its index.
    ///
    /// `page_id` is the store row this tab is opening for (`/reopen`, session restore, `/focus_page`
    /// on an unheld row), named at pane creation so the first `/page_open` carries it — the URL is
    /// not the identity and there is no URL-keyed revive table to race with.
    fn open(&self, url: &str, foreground: bool, page_id: u64) -> Option<usize> {
        self.open_with_opener(url, foreground, page_id, "")
    }

    /// Open a tab knowing which page's tab asked for it: the new pane carries that opener's target id
    /// so its `/page_open` backfills `parent_id` in the store (the console index draws the tree from
    /// it). `opener_id` is empty when an external tool or a restore opens the tab.
    fn open_with_opener(
        &self,
        url: &str,
        foreground: bool,
        page_id: u64,
        opener_id: &str,
    ) -> Option<usize> {
        // Every new tab (omnibar, hints, `/tab_open`, `/reopen`, restore, CLI) funnels through
        // here, so a path-like address becomes a `file://` url before it is classified (a `.md`
        // path is only a document url once it carries its scheme).
        let url = resolve_url_if_local(url);
        let view_url = view_url_for(&url, page_id);
        let (view, id) = make_view(&self.window, self.instance.clone(), &view_url)?;
        if let Some(window) = self.window.borrow().as_ref() {
            let mut child = View::from(&view);
            window.add_child_view(Some(&mut child));
            child.set_visible(0);
        }
        let mut tabs = self.tabs.borrow_mut();
        tabs.push(Tab::new(view, &url, id, page_id, opener_id.to_string()));
        let index = tabs.len() - 1;
        drop(tabs);
        if foreground {
            self.show(index);
        } else {
            self.notify();
        }
        Some(index)
    }

    /// The console's tab, made if this strip has none. Bare `a` is the reason it exists as a function:
    /// the console is not a special window, so finding it is a tab lookup — and `a` goes to the
    /// **index** surface (`index`), not wherever the console was left (setting/hook/…).
    fn console(&self) {
        if let Some(index) = self
            .tabs
            .borrow()
            .iter()
            .position(|t| t.url().starts_with(CONSOLE))
        {
            let frame = self.tabs.borrow()[index]
                .browser()
                .and_then(|browser| browser.main_frame());
            if let Some(frame) = frame {
                let code = CefString::from(INDEX_CALL);
                frame.execute_java_script(Some(&code), None, 0);
            }
            self.show(index);
        } else {
            self.open(CONSOLE, true, 0);
        }
    }

    /// Step through the strip's tabs by MRU order (most recently viewed first), wrapping. Direction
    /// is `+1` (next, down the recency list) or `-1` (previous). The tab on screen is part of the
    /// order, so pressing on walks the whole list instead of toggling between two tabs.
    fn step(&self, by: isize) {
        let ids: Vec<u64> = self
            .tabs
            .borrow()
            .iter()
            .map(|tab| tab.pane.page_id.get())
            .collect();
        let len = ids.len();
        if len < 2 {
            return;
        }
        let order = RECENT.with(|recent| mru_order(&ids, &recent.borrow()));
        let now = self.active.get();
        let at = order.iter().position(|&i| i == now).unwrap_or(0) as isize;
        let next = order[(at + by).rem_euclid(len as isize) as usize];
        if next == now {
            return;
        }
        STEPPING.set(true);
        self.show(next);
        STEPPING.set(false);
    }

    /// Whether the tab on screen is the console — the one page that is never closed and never
    /// navigated away from (ADR-0006).
    fn on_console(&self) -> bool {
        self.tabs
            .borrow()
            .get(self.active.get())
            .is_some_and(|tab| !closable(tab.url()))
    }

    /// This window's instance number (`0` = main, `N` = sidecar N).
    pub(crate) fn instance_number(&self) -> u32 {
        self.instance.get()
    }

    // ---- the window's half of the inventory ----

    /// Register this window with whatever side answers `/focus_page`. Called once, when CEF has made
    /// the OS window: before that there is no window to raise, and a registration would be a promise
    /// the daemon could not keep.
    fn register(&self) {
        let Some(registry) = registry() else { return };
        let id = registry.register(std::process::id(), sink());
        *self.registration.borrow_mut() = Some(id.clone());
        crate::trace(&format!("window {id} registered"));
        self.publish();
    }

    /// Withdraw the registration. The window is gone, so a click on one of its pages must not be routed
    /// to it any more — this is the in-process half of what a closed socket does for a separate window.
    fn unregister(&self) {
        let Some(id) = self.registration.borrow_mut().take() else {
            return;
        };
        if let Some(registry) = registry() {
            registry.unregister(&id);
        }
        crate::trace(&format!("window {id} unregistered"));
    }

    /// Say what this window holds: one row per browser that knows its page, whether a console tab is
    /// among them, and its instance number. Called whenever that changes — a `/page_open` answer, a tab
    /// closing, a tab opening, an activation, a role change. It is the inventory's only source of truth.
    fn publish(&self) {
        let Some(registry) = registry() else { return };
        let Some(id) = self.registration.borrow().clone() else {
            return;
        };
        let mut pages: Vec<(u64, String)> = Vec::new();
        let mut console = false;
        {
            let tabs = self.tabs.borrow();
            for tab in tabs.iter() {
                if tab.url().starts_with(CONSOLE) {
                    console = true;
                }
                let Some(browser) = tab.browser() else {
                    continue;
                };
                let page = tab.pane.page_id.get();
                if page != 0 {
                    pages.push((page, format!("w{}", browser.identifier())));
                }
            }
        }
        let instance = self.instance.get();
        let active_page = self.active_page.get();
        crate::trace(&format!(
            "window {id} (instance {instance}) reports {} page(s), console {console}, active {active_page}",
            pages.len()
        ));
        if registry.update(&id, pages.clone(), console, instance, active_page) {
            return;
        }
        // Not registered any more (the daemon dropped the registration — a failed frame does that, and
        // so does a daemon restart). A window nobody can route to is a window whose rows do nothing, so
        // register again rather than keep publishing into nothing.
        let fresh = registry.register(std::process::id(), sink());
        registry.update(&fresh, pages, console, instance, active_page);
        *self.registration.borrow_mut() = Some(fresh);
    }
}

// ================= the daemon's end of a window =================

/// The inventory this process reports to. One per process, installed before CEF starts: `window` mode
/// hands over the daemon's own registry, and a build without one simply has no registrations (the
/// strips then keep to themselves, which is what a window shown by a test harness wants).
static REGISTRY: OnceLock<Arc<dyn Registry>> = OnceLock::new();

/// Install the registry. Called once, before `initialize`.
pub fn attach_registry(registry: Arc<dyn Registry>) {
    let _ = REGISTRY.set(registry);
}

fn registry() -> Option<Arc<dyn Registry>> {
    REGISTRY.get().cloned()
}

/// The sink a frame travels in.
///
/// It can be called from any thread — the daemon's connection thread, or this one when the console's
/// click arrives through the verbs — so it does no CEF work at all: it posts a task and returns. A
/// frame that ran `Window::activate` on the caller's thread would be a blocking CEF call from inside a
/// callback, which is the one thing CEF will not tolerate.
pub fn sink() -> Sink {
    Arc::new(|line: &str| {
        post_frame(line);
        Ok(())
    })
}

/// Post a frame to the UI thread, where windows may be raised and tabs activated.
pub fn post_frame(line: &str) {
    let mut task = Deliver::new(line.to_string());
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
}

// One frame, carried onto the UI thread. A `String` because a task outlives the borrow it was made
// from, and a frame is four fields of JSON.
wrap_task! {
    struct Deliver {
        line: String,
    }

    impl Task {
        fn execute(&self) {
            let answer = frame(&self.line);
            crate::trace(&format!("frame {} → {answer}", self.line));
        }
    }
}

/// Answer one frame. A frame is an ordinary verb request, so it takes the same path a page's command
/// takes (`ipc::browser_command`) — the difference is only who asked.
pub fn frame(line: &str) -> String {
    match crate::ipc::browser_command(line, None) {
        Some(answer) => answer,
        None => r#"{"ok":false,"err":"no window answers this frame"}"#.to_string(),
    }
}

// ================= the daemon going away =================

/// Why this process ended, when the answer is "the daemon went away".
///
/// A window is a **client** of the daemon (ADR-0002): the store, the rows and the console all live in a
/// process this one is not, so a lost connection is not a degraded window — it is a window with no data
/// behind it. The reason is kept here so `main` can exit non-zero with the same sentence.
static LOST: Mutex<Option<String>> = Mutex::new(None);

/// The connection to the daemon is gone: record why, and end the message loop.
///
/// Called from whatever thread noticed — the socket reader — so the CEF half is a *posted task*: quitting
/// the message loop from a non-UI thread is not something CEF allows.
pub fn gone(reason: &str) {
    if let Ok(mut slot) = LOST.lock()
        && slot.is_none()
    {
        *slot = Some(reason.to_string());
    }
    let mut task = Quit::new(reason.to_string());
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
}

/// The lost connection, if the message loop ended because of one.
pub fn lost() -> Option<String> {
    LOST.lock().ok().and_then(|slot| slot.clone())
}

// A window closing because its data did. One line on stderr, then the loop ends: a window that stays up
// with no store answers every click with nothing, which is the silent half-work this whole arrangement
// exists to delete.
wrap_task! {
    struct Quit {
        why: String,
    }

    impl Task {
        fn execute(&self) {
            // Printed by `main` when the loop returns, with the same sentence and a non-zero exit: one
            // report of one fact, in the place that decides the process's verdict.
            crate::trace(&format!("quitting: {}", self.why));
            quit_message_loop();
        }
    }
}

/// Raise the window that holds `target_id` (`w7`) and activate that tab. The answer is JSON because
/// the frame's caller is a verb, and a verb's answer is what the console reads.
pub fn focus_target(target_id: &str) -> String {
    focus_target_with_locator(target_id, None)
}

/// Like [`focus_target`], and when a chapter row named a locator, tell the raised reader to jump to
/// it (`__skiff_reader("goto", locator)`).
pub fn focus_target_with_locator(target_id: &str, locator: Option<&str>) -> String {
    let id: i32 = match target_id.trim_start_matches('w').parse() {
        Ok(id) => id,
        Err(_) => {
            return json!({ "ok": false, "err": format!("{target_id:?} is not a browser id") })
                .to_string();
        }
    };
    // Find first, act second: `show` borrows the same tab list the search holds.
    let hit = STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            for (index, tab) in tabs.iter().enumerate() {
                if tab.holds(id) {
                    return Some((strip.clone(), index));
                }
            }
        }
        None
    });
    let Some((strip, index)) = hit else {
        return json!({ "ok": false, "err": format!("no window holds {target_id}") }).to_string();
    };
    strip.show(index);
    raise_strip(&strip);
    strip.publish();
    if let Some(locator) = locator {
        let browser = strip.tabs.borrow().get(index).and_then(|tab| tab.browser());
        if let Some(frame) = browser.and_then(|b| b.main_frame()) {
            let code = format!(
                "window.__skiff_reader && window.__skiff_reader(\"goto\", {:?})",
                locator
            );
            frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
        }
    }
    json!({ "ok": true, "tab": index }).to_string()
}

/// Raise a strip's OS window: CEF's own bring-to-top/activate first, then the compositor's seam
/// (a Wayland compositor needs its own call). Shared by every jump and move that lands in a window.
fn raise_strip(strip: &Rc<Strip>) {
    let title = {
        let tabs = strip.tabs.borrow();
        let page = tabs
            .get(strip.active.get())
            .map(|tab| tab.pane.title.borrow().clone())
            .unwrap_or_default();
        window_title(&page, strip.instance.get())
    };
    if let Some(window) = strip.window.borrow().as_ref().map(retain) {
        window.bring_to_top();
        window.activate();
    }
    if let Some(desktop) = DESKTOP.get() {
        desktop.raise(&title, std::process::id());
    }
}

/// Install the compositor seam (one call, before CEF starts).
pub fn attach_desktop(desktop: Arc<dyn crate::Desktop>) {
    let _ = DESKTOP.set(desktop);
}

static DESKTOP: OnceLock<Arc<dyn crate::Desktop>> = OnceLock::new();

/// One page being moved between window instances: its old browser closes asynchronously, and
/// `do_close` performs the move once the tab is actually gone (it is not a close of the page: no
/// `/page_close`, no session forget, no row change).
struct MoveRequest {
    page_id: u64,
    url: String,
    instance: u32,
}

thread_local! {
    static MOVING: RefCell<Vec<MoveRequest>> = const { RefCell::new(Vec::new()) };
}

/// The strip holding `browser`, copied out of the thread-local so the borrow does not outlive the call.
pub fn strip_of(browser: &Browser) -> Option<Rc<Strip>> {
    let id = browser.identifier();
    STRIPS.with(|strips| {
        strips
            .borrow()
            .iter()
            .find(|strip| strip.tabs.borrow().iter().any(|tab| tab.holds(id)))
            .cloned()
    })
}

/// The target id of `browser`'s page: the name the daemon resolves back to a row when a child page
/// reports it as its `opener_id`.
pub(crate) fn opener_of(browser: &Browser) -> String {
    format!("w{}", browser.identifier())
}

/// The store row this browser is showing: 0 until its `/page_open` answered, and for the console.
fn pane_page_id(browser: &Browser) -> u64 {
    let id = browser.identifier();
    strip_of(browser)
        .and_then(|strip| {
            let tabs = strip.tabs.borrow();
            tabs.iter()
                .map(|tab| &tab.pane)
                .find(|pane| pane.has(id))
                .map(|pane| pane.page_id.get())
        })
        .unwrap_or(0)
}

/// Whether the row behind this browser is pinned in the store. The daemon is the single source: the
/// pin is toggled from the page's bottom bar or the console, neither of which the browser process sees
/// before the next decision.
fn page_is_pinned(browser: &Browser) -> bool {
    let page_id = pane_page_id(browser);
    if page_id == 0 {
        return false;
    }
    let answer =
        crate::ipc::daemon(&json!({ "verb": "/page_get", "page_id": page_id }).to_string());
    serde_json::from_str::<Value>(&answer)
        .ok()
        .and_then(|v| v.get("page")?.get("pinned")?.as_bool())
        .unwrap_or(false)
}

/// The address currently in the main frame, or the empty string before there is one.
fn frame_url_of(browser: &Browser) -> String {
    browser
        .main_frame()
        .map(|frame| crate::ipc::userfree_to_string(&frame.url()))
        .unwrap_or_default()
}

/// Whether the main frame is showing our `data:text/html` error document. That document is a
/// transient notice, not the pinned page row it replaced: navigation and the omnibar treat it as
/// an ordinary unanchored tab.
fn showing_error_page(browser: &Browser) -> bool {
    frame_url_of(browser).starts_with("data:text/html")
}

/// Write the store row this pane names (0 before `/page_open` answers or after detaching).
fn set_pane_page_id(browser: &Browser, value: u64) {
    let Some(strip) = strip_of(browser) else {
        return;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id)) {
        pane.page_id.set(value);
    }
}

fn remember_last_url(browser: &Browser, url: &str) {
    if url.is_empty() {
        return;
    }
    let Some(strip) = strip_of(browser) else {
        return;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id)) {
        *pane.last_url.borrow_mut() = url.to_string();
    }
}

fn last_url_of(browser: &Browser) -> Option<String> {
    let strip = strip_of(browser)?;
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    let pane = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id))?;
    let url = pane.last_url.borrow().clone();
    (!url.is_empty()).then_some(url)
}

fn mark_error_page(browser: &Browser, value: bool) {
    let Some(strip) = strip_of(browser) else {
        return;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id)) {
        pane.error_page.set(value);
    }
}

fn take_error_page(browser: &Browser) -> bool {
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    tabs.iter()
        .map(|tab| &tab.pane)
        .find(|pane| pane.has(id))
        .is_some_and(|pane| pane.error_page.replace(false))
}

/// A pane leaving the error page of a pinned row: close the pinned row with its pin and URL intact
/// and drop its browser target so the new navigation makes a row of its own.
fn detach_pinned_error_row(browser: &Browser, next_url: &str) {
    let id = pane_page_id(browser);
    if id == 0 {
        return;
    }
    let answer = crate::ipc::daemon(&json!({ "verb": "/page_get", "page_id": id }).to_string());
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return;
    };
    let Some(page) = value.get("page") else {
        return;
    };
    let pinned = page.get("pinned").and_then(Value::as_bool).unwrap_or(false);
    let old_url = page.get("url").and_then(Value::as_str).unwrap_or("");
    if !pinned || without_fragment(old_url) == without_fragment(next_url) {
        return;
    }
    report(browser, "/page_close", |body| {
        body.insert("page_id".into(), json!(id));
        body.insert("detach".into(), json!(true));
    });
    set_pane_page_id(browser, 0);
}

/// A page that must not be navigated away from: the console (ADR-0006) and a pinned page. An
/// in-place destination becomes a tab beside it, and a top-level link clicked inside it opens a new
/// tab instead of replacing it. An error document is not the pinned page: it can be navigated away.
fn cannot_navigate(browser: &Browser) -> bool {
    if strip_of(browser).is_some_and(|strip| strip.on_console()) {
        return true;
    }
    !showing_error_page(browser) && page_is_pinned(browser)
}

/// The row `url` already has in this context (fragment ignored), from `/page_for_url`: its id and
/// whether it is live (a tab holds it). One url is one row whatever its pin; a document answers
/// its root row (ADR-0012). The open doors use the id — a link the list already holds is focused
/// (live) or revived under its own id (closed), never copied into a second row; a navigation
/// redirect uses `live` — a closed row is not redirected, the landing `/page_open` takes it over.
fn row_for_url(url: &str) -> Option<(u64, bool)> {
    if url.is_empty() {
        return None;
    }
    let answer = crate::ipc::daemon(&json!({ "verb": "/page_for_url", "url": url }).to_string());
    let value: Value = serde_json::from_str(&answer).ok()?;
    let id = value.get("page_id")?.as_u64()?;
    let live = value.get("live").and_then(Value::as_bool).unwrap_or(false);
    Some((id, live))
}

/// The identity row's id for `url`, if the list already holds one (the open doors' question).
fn page_for_url(url: &str) -> Option<u64> {
    row_for_url(url).map(|(id, _)| id)
}

/// Bring the live pane holding `page_id` to the front; false when no tab holds it.
fn focus_live_page(page_id: u64) -> bool {
    let Some((strip, index, _browser)) = live_page(page_id) else {
        return false;
    };
    strip.show(index);
    raise_strip(&strip);
    strip.publish();
    true
}

/// `url` without its fragment: a `#section` link is a jump within the same document.
fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Whether loading `target` from `current` stays on the same document (a reload or an in-page jump),
/// which a pinned page may do. Empty, `about:blank` and the `data:` error document are not a page yet.
fn same_document(current: &str, target: &str) -> bool {
    if current.is_empty() || current == "about:blank" || current.starts_with("data:text/html") {
        return true;
    }
    without_fragment(current) == without_fragment(target)
}

/// Paper, not ink. CEF's C++ `CefBrowserSettings` defaults the background to white, but this binding's
/// `Default` zeroes the struct — and a zero colour is transparent black, so every page that does not
/// paint its own background (and every gap before the first paint) showed the window's black.
pub fn paper_settings() -> BrowserSettings {
    paper()
}

/// The `CefBrowserSettings` skiff hands every page — one definition, used by a window, by a tab and by
/// the off-screen collector.
///
/// Two decisions live here, and only two:
///
/// 1. `background_color` is white. CEF's C++ default is what `memset` leaves, i.e. transparent black,
///    so a page that does not paint its own background showed the window's black. See the note the
///    binding forced on us above.
/// 2. **Every font field stays at zero — because zero is stock, not a shortcut.** The font fields
///    (`standard_font_family`…`fantasy_font_family`, `default_font_size`, `default_fixed_font_size`,
///    `minimum_font_size`, `minimum_logical_font_size`, `default_encoding`, `remote_fonts`,
///    `javascript`) live on this struct, not on `cef::Settings`, and CEF's own C++ constructor sets
///    none of them: `CefStructBase::Init` memsets the struct and then sets `size`. libcef therefore
///    treats `0`/empty as "use my default", which it fills from the same `WebPreferences` a stock
///    Chromium uses.
///
/// That is measured, not assumed: a probe page rendering in a skiff collector and in stock Chromium
/// reports the same `getComputedStyle(body).fontSize` (16px), the same `<pre>` size (13px), and the
/// same `canvas.measureText` width at `16px sans-serif|serif|monospace` (410.03 / 376.38 / 518.40 px),
/// and at device scale 1.75 as well as 1.0. Writing `default_font_size = 16` here would not restore a
/// stock value — it would invent one CEF does not set, and freeze it against the engine's own default.
fn paper() -> BrowserSettings {
    BrowserSettings {
        background_color: 0xFFFF_FFFF,
        ..Default::default()
    }
}

/// A browser view for `url`, owned by nothing yet: the caller adds it to a window or to a strip.
///
/// The returned [`PaneId`] is the pane's half of the same fact the client holds: CEF makes the browser
/// asynchronously, so the id is not knowable here — it is written into this slot from `on_after_created`,
/// before any load, any title and any close can ask for it. The window's instance number rides along
/// in a shared `Cell` so the title handler (`Chrome`) can name the window with it.
fn make_view(
    window: &WindowSlot,
    instance: Rc<Cell<u32>>,
    url: &str,
) -> Option<(BrowserView, PaneId)> {
    let id: PaneId = Rc::new(Cell::new(0));
    let mut client = SkiffClient::new(window.clone(), id.clone(), instance);
    let target = CefString::from(url);
    let settings = paper();
    let mut view_delegate = SkiffBrowserView::new();
    let view = browser_view_create(
        Some(&mut client),
        Some(&target),
        Some(&settings),
        None,
        None,
        Some(&mut view_delegate),
    )?;
    Some((view, id))
}

// ================= keys =================

wrap_keyboard_handler! {
    struct Keys;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::_XEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let mut browser = browser;
            let Some(event) = event else { return 0 };
            // RAWKEYDOWN is the pre-IME press. Swallowing CHAR as well would eat the key entirely.
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            let alt = event.modifiers & ALT_DOWN != 0;
            let shift = event.modifiers & SHIFT_DOWN != 0;
            let ctrl = event.modifiers & CONTROL_DOWN != 0;
            // Ctrl and Meta stay the page's (and the compositor's) except for Ctrl+i, which opens
            // this tab's DevTools in inspect mode, or focuses its already-open DevTools window; Alt
            // is ours because the strip needs keys no page can claim.
            if event.modifiers & !(ALT_DOWN | SHIFT_DOWN | CONTROL_DOWN) != 0 {
                return 0;
            }
            if ctrl {
                let vk = (event.windows_key_code & 0xff) as u8;
                if !alt && !shift && vk.eq_ignore_ascii_case(&b'i') {
                    return i32::from(devtools(browser));
                }
                return 0;
            }
            // Two claims the page can have on the keyboard, both read here rather than asked for: hints
            // up (their labels are the page's to read, so `s`, `d` and `e` must reach the listener
            // choosing a link), and a caret in a text field (where `d` is a letter). Both are per
            // browser: a flag left on a hidden tab must not silence the page being shown.
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let claimed = session_open(browser_id);
            let typing = editable(browser_id);
            // Escape is the last-resort way out of a claimed session: the page still receives it
            // (so hints/omnibar/help close normally), but the claim is dropped first. A page script
            // that died before closing can then never leave every shortcut dead.
            if claimed && (event.windows_key_code & 0xff) == 27 {
                set_session_open(browser_id, false);
                set_editable_flag(browser_id, false);
            }
            let mut key = event.character as u8;
            // CEF's Linux pre-key event carries the unshifted character for RAWKEYDOWN while still
            // reporting SHIFT_DOWN (`Shift+z` arrived as char 122, mods=2, winvk=90). Restore the
            // shifted glyph so the uppercase bindings (`Z`, `S`, `O`, `D`, `E`, `G`, …) mean what
            // the keymap says.
            if shift && key.is_ascii_lowercase() {
                key = key.to_ascii_uppercase();
            }
            // With Alt, some layouts deliver a dead/zero character for digits; the Windows virtual key
            // still carries the digit. Restore it so `Alt+1` is `move to sidecar 1`.
            if alt && !key.is_ascii_digit() {
                let vk = (event.windows_key_code & 0xff) as u8;
                if vk.is_ascii_digit() {
                    key = vk;
                }
            }
            // A `y` waiting for its second key takes this one — and only if it is one of the two. Any
            // other key acts as if the sequence had never started: a swallowed keystroke reads as a
            // broken keyboard, and the wait has expired by then, so nothing stays pending for ever.
            let sequence_open = sequence_is_open(browser_id);
            let yanked = if sequence_open {
                let matched = if !alt && !claimed && !typing {
                    waiting_yank(browser_id, key)
                } else {
                    sequence_take(browser_id);
                    None
                };
                if let Some(b) = browser.as_mut() {
                    clear_sequence(b);
                }
                matched
            } else {
                None
            };
            if let Some(what) = yanked {
                return i32::from(yank_now(browser, what));
            }
            // A destination digit: `1s` = hint into sidecar 1. Bare digits are a prefix, not a
            // command; the next key must be `s` within the sequence window, or the digit is dropped
            // and the key acts normally. While it waits, the page's status bar shows the digit to
            // the left of its progress; consuming the prefix clears it.
            if !claimed && !typing && !alt {
                let pending = DIGIT_PREFIX.with(|slot| slot.take());
                if let Some((target, at)) = pending
                    && at.elapsed() <= prefix_wait() && key == b's' {
                        show_prefix(&mut browser, "");
                        return i32::from(session_target(browser, target, true));
                    }
                if key.is_ascii_digit() {
                    let text = (key as char).to_string();
                    DIGIT_PREFIX.with(|slot| {
                        slot.set(Some((u32::from(key - b'0'), std::time::Instant::now())))
                    });
                    show_prefix(&mut browser, &text);
                    return 1;
                }
                if pending.is_some() {
                    show_prefix(&mut browser, "");
                }
            }
            let Some(action) = live_action(key, alt, claimed, typing) else {
                return 0;
            };
            let hit = match action {
                Action::Console => console(browser),
                Action::ConsoleMenu => menu(browser),
                Action::StepTab(by) => step_tab(browser, by),
                Action::Session(call) => session(browser, call),
                Action::MoveTo(instance) => move_to(browser, instance),
                Action::Close => close(browser),
                Action::CloseUnread => close_without_reading(browser),
                Action::RestoreClosed => restore_closed(browser),
                Action::Scroll(mv) => scroll(browser, mv),
                Action::History(by) => history(browser, by),
                Action::Reload => reload(browser),
                Action::Focus => call(browser, FOCUS_FIELD),
                Action::Export => export_md_dialog(browser),
                Action::ToggleMd => toggle_md(browser),
                Action::OpenSource => call(browser, MD_SOURCE_CALL),
                Action::FillPassword => call(browser, FILL_PASSWORD_CALL),
                Action::Find => find(browser),
                Action::Yank => begin_yank(browser),
                Action::Help => help(browser),
                Action::Reader(op) => reader(browser, op),
            };
            i32::from(hit)
        }
    }
}

/// What a keypress asks for, before anything has a browser to ask it of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Console,
    ConsoleMenu,
    StepTab(isize),
    Session(session::Session),
    /// `Alt+digit`: move the current page to window instance `0` (main) or `N` (sidecar N).
    MoveTo(u32),
    Close,
    /// Capital `Z`: close the tab without marking the page read.
    CloseUnread,
    /// Capital `X`: reopen the most recently closed page (oldest after repeating).
    RestoreClosed,
    Scroll(Move),
    /// History, by `-1` (back) or `+1` (forward).
    History(i32),
    Reload,
    /// Put the caret in the page's first field (`i`).
    Focus,
    /// Save the captured markdown to a chosen directory (`m`).
    Export,
    /// Toggle between the captured markdown view and the original page (`v`).
    ToggleMd,
    /// On a rendered markdown page, open the page its frontmatter names (`M`).
    OpenSource,
    /// Ask the extension host for this site's credentials and fill the login form (`b`).
    FillPassword,
    /// Find text in the page (`/`): opens the page find bar.
    Find,
    /// `y`: the first key of a two-key sequence (`yy` address, `yt` title).
    Yank,
    /// `?`: the keymap help overlay.
    Help,
    /// Reader-page operations: runs `window.__skiff_reader(op)`; a no-op on ordinary pages.
    Reader(&'static str),
}

/// A scroll move, named the way the page understands it.
///
/// The arithmetic is the page's, and it has to be: one line is a line of *that document's* text, a page
/// is a share of a viewport the browser process cannot measure, and the share itself is a config key
/// (`scroll { overlapPercent }`). So the table names the move and `scroll.js` carries it out — the same
/// split mudra had, for the same reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Lines of the document's own type, signed.
    Line(i32),
    /// Columns, signed: one column is one line high, as it is in every terminal and in mudra.
    Column(i32),
    /// Half a viewport, signed.
    Half(i32),
    /// A whole viewport less the overlap, signed.
    Page(i32),
    Top,
    Bottom,
}

impl Move {
    /// The call into `scroll.js`. One place, so a name cannot drift between the table and the page.
    fn call(self) -> String {
        let (what, count) = match self {
            Move::Line(n) => ("line", n),
            Move::Column(n) => ("column", n),
            Move::Half(n) => ("half", n),
            Move::Page(n) => ("page", n),
            Move::Top => ("top", 0),
            Move::Bottom => ("bottom", 0),
        };
        format!("window.__skiff_scroll_by && window.__skiff_scroll_by(\"{what}\", {count})")
    }
}

/// The key table: ADR-0006's, plus every row of mudra's that still names something skiff has.
///
/// Pure on purpose: the interesting part is *which* key does what, and that is worth a test that needs
/// no window.
///
/// Two families, three destinations. `s` follows a link you can see, `o` opens one you can name. Shift
/// puts it in a new tab of this window, `Alt+s` is that tab in the background, `Alt+o` aims the
/// omnibar at a sidecar — a modifier rather than a mode switch. `a` is one toggle: from a page to
/// the index, from the index back to the page that was showing (ADR-0006) — and `Alt+a` lists the
/// surfaces of the index.
///
/// The rest is mudra's table, ported rather than paraphrased (docs/ADR-0006 carries the two side by
/// side):
///
/// - moving, `e`/`E` and `d`/`D`+`SPC`: half a page on the plain key, a whole page on its shift form, the
///   small move on the cheap key because it is the one you repeat. `h`/`j`/`k`/`l` move a line at a time,
///   `g`/`G` jump to the ends;
/// - `w`/`r` walk the page's own history; `:` opens the blank command line, `o`/`O` the prefilled `open `/`new `/`Alt+o` forms (with `q`/`Q` as the omnibar's second pair, swapped with the index key on 2026-12-16); `f` reloads it, `i` puts the caret in the first field;
/// - `x`/`c` walk the strip in MRU order (most recently viewed first) — mudra walked its open-page
///   list, and in skiff that list *is* this window's tabs, so `x`/`c` and `Alt+j`/`Alt+k` are aliases
///   on one walk;
/// - `?` shows the keymap (reads `/keymap`), `m` exports the page as markdown, `M` on a rendered markdown
///   document goes back to the page its frontmatter names, `yy`/`yt` copy its address or title.
///
/// What is deliberately not here: `t` (mudra's tag prompt — tags are the console's, and `a` is the way
/// there), `P` (its old page list — lowercase `p` now lists the open pages through the omnibar), and the digit
/// prefix (`30g`), which needs a count that outlives one keypress. `t` is unbound (it used to name sidecars; ADR-0011).
pub fn shortcut(key: u8, alt: bool) -> Option<Action> {
    Some(match (key, alt) {
        // The index, and the surfaces inside it.
        // `q`/`a` swapped 2026-12-16: `a` toggles the index, `q` opens the omnibar (the `o` family's
        // second name), with the modifier/uppercase forms moving with the letter.
        (b'a', false) => Action::Console,
        (b'a', true) => Action::ConsoleMenu,
        // The strip, by ADR-0006's keys and by mudra's walk. `j` is down/next, `k` is up/previous;
        // `x`/`c` is mudra's left-hand page walk (plain `w`/`r` stay history back/forward).
        (b'j', true) => Action::StepTab(1),
        (b'k', true) => Action::StepTab(-1),
        (b'c', false) => Action::StepTab(1),
        (b'x', false) => Action::StepTab(-1),
        // The command line: blank omnibar. `o`/`O`/`Alt+o` open the prefilled forms (`open ` / `new `).
        (b':', false) => Action::Session(session::COMMAND),
        // Two families, three destinations.
        (b's', false) => Action::Session(session::HINT),
        (b'S', false) => Action::Session(session::HINT_TAB),
        (b's', true) => Action::Session(session::HINT_TAB_BG),
        (b'o', false) => Action::Session(session::OMNIBAR),
        (b'o', true) => Action::Session(session::OMNIBAR_WINDOW),
        (b'q', false) => Action::Session(session::OMNIBAR),
        (b'O', false) => Action::Session(session::OMNIBAR_TAB),
        (b'Q', false) => Action::Session(session::OMNIBAR_TAB),
        // `Alt+digit`: move this page to window instance 0 (main) or N (sidecar N).
        (b'0'..=b'9', true) => Action::MoveTo(u32::from(key - b'0')),
        // The open pages across every window, as an omnibar list with the instance marker.
        (b'p', false) => Action::Session(session::PAGES),
        // Moving in the page.
        (b'e', false) => Action::Scroll(Move::Half(-1)),
        (b'E', false) => Action::Scroll(Move::Page(-1)),
        (b'd', false) => Action::Scroll(Move::Half(1)),
        (b'D', false) => Action::Scroll(Move::Page(1)),
        (b' ', false) => Action::Scroll(Move::Page(1)),
        (b'k', false) => Action::Scroll(Move::Line(-1)),
        (b'j', false) => Action::Scroll(Move::Line(1)),
        (b'h', false) => Action::Scroll(Move::Column(-1)),
        (b'l', false) => Action::Scroll(Move::Column(1)),
        (b'g', false) => Action::Scroll(Move::Top),
        (b'G', false) => Action::Scroll(Move::Bottom),
        (b'w', false) => Action::History(-1),
        (b'r', false) => Action::History(1),
        // The page itself.
        (b'f', false) => Action::Reload,
        (b'i', false) => Action::Focus,
        (b'm', false) => Action::Export,
        (b'v', false) => Action::ToggleMd,
        (b'M', false) => Action::OpenSource,
        (b'b', false) => Action::FillPassword,
        (b'/', false) => Action::Find,
        (b'y', false) => Action::Yank,
        (b'z', false) => Action::Close,
        (b'Z', false) => Action::CloseUnread,
        (b'X', false) => Action::RestoreClosed,
        // `?` is Shift+/ on a US layout; `event.character` carries the shifted glyph already.
        (b'?', false) => Action::Help,
        // Reader operations (a no-op on pages without `__skiff_reader`).
        (b't', false) => Action::Reader("toc"),
        (b']', false) => Action::Reader("next"),
        (b'[', false) => Action::Reader("prev"),
        (b'=', false) => Action::Reader("zoomin"),
        (b'-', false) => Action::Reader("zoomout"),
        (b'_', false) => Action::Reader("zoomreset"),
        _ => return None,
    })
}

/// What a keypress takes, if anything: the table above, minus the keys the page has claimed.
///
/// Both claims arrive as flags the handler reads before doing any work, since a pre-key event cannot
/// wait for the renderer to answer. One gate for both, and Alt does not escape them: while a field is
/// being typed into, the keyboard is the field's.
pub fn take(key: u8, alt: bool, session: bool, editable: bool) -> Option<Action> {
    if session || editable {
        return None;
    }
    shortcut(key, alt)
}

/// Derive the rail's strip fields from a merged config and cache them for the pushed snapshot and
/// `/rail_state`.
fn cache_rail_geometry(config: &Value) {
    let mut geometry = serde_json::Map::new();
    for (key, into) in [
        ("stripWidth", "width"),
        ("stripInset", "inset"),
        ("stripLength", "length"),
        ("stripCorner", "corner"),
        ("stripGradient", "gradient"),
        ("stripActive", "active"),
        ("scrollbarWidth", "scrollbarWidth"),
        ("scrollbarInset", "scrollbarInset"),
        ("scrollbarColor", "scrollbarColor"),
    ] {
        if let Some(value) = config.get(key)
            && !value.is_null()
        {
            geometry.insert(into.to_string(), value.clone());
        }
    }
    if let Ok(mut slot) = RAIL_GEOMETRY.lock() {
        *slot = Some(geometry);
    }
}

/// Widgets the reader's EPUB CSP allows remote images/fonts/styles for (`reader { remoteAssets }`).
/// Cached here beside the rail geometry so the scheme handler can read it without asking daemon.
static READER_REMOTE_ASSETS: AtomicBool = AtomicBool::new(false);

pub(crate) fn reader_remote_assets() -> bool {
    READER_REMOTE_ASSETS.load(Ordering::Relaxed)
}

/// Cache the digit-prefix deadline with the rest of the config this process reads locally.
fn cache_prefix_timeout(config: &Value) {
    let ms = config
        .get("hintPrefixTimeout")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
        .unwrap_or(3500)
        .clamp(200, 60_000);
    PREFIX_TIMEOUT_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// Cache the key-sequence deadline (`sequence { timeout }` in config, flat key `seqTimeout`).
fn cache_sequence_timeout(config: &Value) {
    let ms = config
        .get("seqTimeout")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
        .unwrap_or(1200)
        .clamp(100, 60_000);
    SEQUENCE_TIMEOUT_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// Install config `keybindings` overrides. Called before the message loop starts (from `/config`)
/// and on every `/config_changed` push. An overridden action answers only its override keys; every
/// other action keeps the defaults from `skiff-keys`.
pub fn set_keybindings(config: &Value) {
    cache_rail_geometry(config);
    cache_prefix_timeout(config);
    cache_sequence_timeout(config);
    READER_REMOTE_ASSETS.store(
        config
            .get("readerRemoteAssets")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        Ordering::Relaxed,
    );
    let overrides = config
        .get("keybindings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let map = skiff_keys::effective_map(&overrides);
    KEYMAP.with(|slot| *slot.borrow_mut() = Some(map));
}

/// The action name in `skiff-keys` spelled as the handler's `Action`.
pub fn action_for_name(name: &str) -> Option<Action> {
    Some(match name {
        "index" => Action::Console,
        "indexSurfaces" => Action::ConsoleMenu,
        "command" => Action::Session(session::COMMAND),
        "hint" => Action::Session(session::HINT),
        "hintTab" => Action::Session(session::HINT_TAB),
        "hintTabBg" => Action::Session(session::HINT_TAB_BG),
        "omnibar" => Action::Session(session::OMNIBAR),
        "omnibarTab" => Action::Session(session::OMNIBAR_TAB),
        "omnibarWindow" => Action::Session(session::OMNIBAR_WINDOW),
        "pages" => Action::Session(session::PAGES),
        "insert" => Action::Focus,
        "help" => Action::Help,
        "nextTab" => Action::StepTab(1),
        "prevTab" => Action::StepTab(-1),
        "halfUp" => Action::Scroll(Move::Half(-1)),
        "pageUp" => Action::Scroll(Move::Page(-1)),
        "halfDown" => Action::Scroll(Move::Half(1)),
        "pageDown" => Action::Scroll(Move::Page(1)),
        "lineUp" => Action::Scroll(Move::Line(-1)),
        "lineDown" => Action::Scroll(Move::Line(1)),
        "columnLeft" => Action::Scroll(Move::Column(-1)),
        "columnRight" => Action::Scroll(Move::Column(1)),
        "top" => Action::Scroll(Move::Top),
        "bottom" => Action::Scroll(Move::Bottom),
        "historyBack" => Action::History(-1),
        "historyForward" => Action::History(1),
        "reload" => Action::Reload,
        "exportMd" => Action::Export,
        "toggleMd" => Action::ToggleMd,
        "openSource" => Action::OpenSource,
        "fillPassword" => Action::FillPassword,
        "find" => Action::Find,
        "yank" => Action::Yank,
        "close" => Action::Close,
        "closeUnread" => Action::CloseUnread,
        "restoreClosed" => Action::RestoreClosed,
        "readerToc" => Action::Reader("toc"),
        "readerNext" => Action::Reader("next"),
        "readerPrev" => Action::Reader("prev"),
        "readerZoomIn" => Action::Reader("zoomin"),
        "readerZoomOut" => Action::Reader("zoomout"),
        "readerZoomReset" => Action::Reader("zoomreset"),
        _ => return None,
    })
}

/// The handler's decision: claims gate it exactly like `take`, then the installed keymap (or the
/// pure default table when no config has arrived yet) names the action.
fn live_action(key: u8, alt: bool, session: bool, editable: bool) -> Option<Action> {
    if session || editable {
        return None;
    }
    KEYMAP.with(|slot| {
        let map = slot.borrow();
        let Some(map) = map.as_ref() else {
            return shortcut(key, alt);
        };
        map.iter()
            .find(|((k, a), _)| *k == key && *a == alt)
            .and_then(|(_, name)| action_for_name(name))
    })
}

/// The second key of a `y` sequence: `yy` copies the page's address, `yt` its title, `ym` the
/// captured markdown's storage path.
///
/// A table of its own rather than a row in [`shortcut`], because the first key is the only one that can
/// be decided without knowing what came before it. The same table feeds the page's sequence menu.
pub fn yank(key: u8) -> Option<Yank> {
    let key = char::from(key);
    let item = skiff_keys::sequence_for("yank")?
        .iter()
        .find(|item| item.key.len() == 1 && item.key.as_bytes()[0] == key as u8)?;
    match item.action {
        "yankUrl" => Some(Yank::Url),
        "yankTitle" => Some(Yank::Title),
        "yankMdPath" => Some(Yank::MdPath),
        _ => None,
    }
}

/// What a `y` sequence's second key names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yank {
    Url,
    Title,
    MdPath,
}

fn yank_menu_items() -> Value {
    Value::Array(
        skiff_keys::sequence_for("yank")
            .unwrap_or(&[])
            .iter()
            .map(|item| json!({ "key": item.key, "label": item.label }))
            .collect(),
    )
}

/// The three places a page session can send what it found, plus the two in-place ones.
pub mod session {
    /// Which destination a hint or omnibar session was started for.
    ///
    /// A value rather than the call string, because one destination is not available on every page:
    /// the console never navigates (ADR-0006), so a session started there sends what it found *beside*
    /// the console instead of under it — [`Session::beside`] is that rule, and it is the browser
    /// process that applies it, since the page cannot know which tab it is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Session {
        Hint,
        HintTab,
        HintTabBg,
        Omnibar,
        OmnibarTab,
        OmnibarWindow,
        Command,
        Pages,
    }

    impl Session {
        /// The call into the page script that starts this session.
        pub fn call(self) -> &'static str {
            match self {
                Session::Hint => {
                    "window.__skiff_hint && window.__skiff_hint(\"instance\", 0, false)"
                }
                Session::HintTab => "window.__skiff_hint && window.__skiff_hint(\"tab\")",
                Session::HintTabBg => "window.__skiff_hint && window.__skiff_hint(\"tab-bg\")",
                Session::Omnibar => "window.__skiff_omnibar && window.__skiff_omnibar(\"open\")",
                Session::OmnibarTab => "window.__skiff_omnibar && window.__skiff_omnibar(\"tab\")",
                Session::OmnibarWindow => {
                    "window.__skiff_omnibar && window.__skiff_omnibar(\"sidecar\")"
                }
                Session::Command => "window.__skiff_omnibar && window.__skiff_omnibar(\"command\")",
                Session::Pages => "window.__skiff_omnibar && window.__skiff_omnibar(\"pages\")",
            }
        }

        /// The same session for a page that must not be navigated away from: in place becomes a tab,
        /// and a sidecar stays a sidecar.
        pub fn beside(self) -> Self {
            match self {
                Session::Omnibar | Session::OmnibarTab => Session::OmnibarTab,
                other => other,
            }
        }
    }

    /// The table's spelling of each destination (`shortcut` returns these; `tests/keys.rs` asserts
    /// them by name).
    pub const HINT: Session = Session::Hint;
    pub const HINT_TAB: Session = Session::HintTab;
    pub const HINT_TAB_BG: Session = Session::HintTabBg;
    pub const OMNIBAR: Session = Session::Omnibar;
    pub const OMNIBAR_TAB: Session = Session::OmnibarTab;
    pub const OMNIBAR_WINDOW: Session = Session::OmnibarWindow;
    pub const COMMAND: Session = Session::Command;
    pub const PAGES: Session = Session::Pages;

    /// `m`: the page as markdown. `markdown.js` walks the DOM and the daemon writes the file — the page
    /// half is here, and it is not a key session: nothing about the page's keys changes while it runs.
    pub const EXPORT_MD: &str = "window.__skiff_export && window.__skiff_export()";
}

/// A reader-page operation (`t`, `[`, `]`, `=`, `-`, `_`): the page owns the action and exposes it
/// through `window.__skiff_reader(op)`; ordinary pages have no such hook and the key is a no-op there.
fn reader(browser: Option<&mut Browser>, op: &'static str) -> bool {
    let Some(browser) = browser else { return false };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    if op == "toc" {
        begin_session(browser.identifier());
    }
    let code = format!("window.__skiff_reader && window.__skiff_reader({:?})", op);
    frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
    true
}

/// `i`: the caret in the page's first field. Installed with `editable.js`, which owns the judgement of
/// what a field is, so `i` cannot focus something `take()` would not yield to.
const FOCUS_FIELD: &str = "window.__skiff_focus_field && window.__skiff_focus_field()";

/// `M`: back to the source page a rendered markdown document's frontmatter names. Only a markdown
/// page carries the hook; on every other page it is a no-op (the page says so instead of guessing).
const MD_SOURCE_CALL: &str = "window.__skiff_md_source && window.__skiff_md_source()";

/// `b`: the page asks `/fill_password` and fills the login form; the browser process runs the ask
/// on a worker thread so the UI stays responsive while a password manager unlocks.
const FILL_PASSWORD_CALL: &str = "window.__skiff_fill_password && window.__skiff_fill_password()";

/// `?`: the page-side keymap overlay. Like hints, the session flag is held until the page's
/// overlay says it closed (`/session_done`), so the keys it shows cannot scroll the page under it.
const HELP_CALL: &str = "window.__skiff_help && window.__skiff_help()";

/// The DevTools frontend's own inspect-element command: open the Elements panel (if some other panel
/// was showing) and press its picker button. CEF's devtools bundle is English, and the button's
/// accessible name is stable (`elements.toggle-element-search`); pressing it (mouse down/up + click)
/// turns on the same picker state as Ctrl+Shift+C. Retries until the toolbar has rendered.
const DEVTOOLS_INSPECT: &str = r#"
(() => {
  let tries = 0;
  let openedElements = false;
  const press = (b) => {
    b.dispatchEvent(new MouseEvent('mousedown', {bubbles: true, cancelable: true, button: 0}));
    b.dispatchEvent(new MouseEvent('mouseup', {bubbles: true, cancelable: true, button: 0}));
    b.click();
  };
  const tick = () => {
    tries++;
    const btn = document.querySelector('[aria-label="Select an element in the page to inspect it"]');
    if (btn) { press(btn); return; }
    if (!openedElements && tries > 10) {
      openedElements = true;
      const tab = Array.from(document.querySelectorAll('[role="tab"]'))
        .find((t) => /Elements/i.test(t.textContent || ''));
      if (tab) press(tab);
    }
    if (tries < 200) setTimeout(tick, 50);
  };
  setTimeout(tick, 50);
})()
"#;

wrap_load_handler! {
    struct DevToolsLoad;

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            let code = CefString::from(DEVTOOLS_INSPECT);
            frame.execute_java_script(Some(&code), None, 0);
        }
    }
}

wrap_client! {
    struct DevToolsClient;

    impl Client {
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(DevToolsLoad::new())
        }
    }
}

fn devtools(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let Some(host) = browser.host() else {
        return false;
    };
    // CEF keeps the association per source browser: when it is already open this call focuses that
    // browser's own DevTools window (window_info/client/settings ignored) rather than making another
    // one, so several windows with their own DevTools never cross-focus.
    if host.has_dev_tools() != 0 {
        host.show_dev_tools(None, None, None, None);
    } else {
        // The DevTools browser is its own window; its client only injects the element-picker
        // command once the frontend is loaded.
        let mut client = DevToolsClient::new();
        host.show_dev_tools(None, Some(&mut client), None, None);
    }
    true
}

/// The page's `/` find bar.
const FIND_CALL: &str = "window.__skiff_find && window.__skiff_find()";
/// On the index, `/` is the store search (the old header search box), not in-page text find.
const CONSOLE_SEARCH_CALL: &str = "window.__skiff_console_search ? window.__skiff_console_search() : (window.__skiff_find && window.__skiff_find())";

fn find(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    let console = strip_of(browser).is_some_and(|strip| strip.on_console());
    let code = if console {
        CONSOLE_SEARCH_CALL
    } else {
        FIND_CALL
    };
    frame.execute_java_script(Some(&CefString::from(code)), None, 0);
    true
}

fn help(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    begin_session(browser.identifier());
    frame.execute_java_script(Some(&CefString::from(HELP_CALL)), None, 0);
    true
}

/// Start a session in the page. The scripts are installed with the page's context (`ipc::HINTS`,
/// `ipc::OMNIBAR`), so this is one call — and until the page reports the session over, its keys are the
/// page's to read.
fn start_session(browser: &mut Browser, code: &str) -> bool {
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    begin_session(browser.identifier());
    frame.execute_java_script(Some(&CefString::from(code)), None, 0);
    true
}

/// `s`: a hint session whose destination instance defaults to the window the reader is in — bare
/// `s` in sidecar 1 targets sidecar 1, and in main targets main.
fn session(browser: Option<&mut Browser>, kind: session::Session) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let strip = strip_of(browser);
    let console = strip.as_ref().is_some_and(|strip| strip.on_console());
    let anchored = console || (!showing_error_page(browser) && page_is_pinned(browser));
    let code = match kind {
        session::Session::Hint => {
            let instance = strip
                .as_ref()
                .map(|strip| strip.instance.get())
                .unwrap_or(0);
            format!("window.__skiff_hint && window.__skiff_hint(\"instance\", {instance}, false)")
        }
        session::Session::Omnibar if anchored => session::Session::OmnibarTab.call().to_string(),
        other => other.call().to_string(),
    };
    start_session(browser, &code)
}

/// `1s`: a hint session whose destination is instance `target` (0 = main, N = sidecar N), explicit,
/// so a row already living elsewhere is moved rather than merely followed.
fn session_target(browser: Option<&mut Browser>, target: u32, explicit: bool) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let code =
        format!("window.__skiff_hint && window.__skiff_hint(\"instance\", {target}, {explicit})");
    start_session(browser, &code)
}

fn move_to(browser: Option<&mut Browser>, instance: u32) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    move_page(browser, instance)
}

fn console(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    if strip.on_console() {
        // `a` on the index returns to the page that was showing (the selected/active page; hints
        // update it as the reader jumps around).
        let id = strip.active_page.get();
        if id == 0 {
            return false;
        }
        let found = strip
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.pane.page_id.get() == id);
        let Some(index) = found else { return false };
        strip.show(index);
        true
    } else {
        strip.console();
        true
    }
}

/// `a` lands on the index (the console's first surface, `index`), even when the console tab was last
/// left on another surface such as settings. If the console is still loading, its default surface is
/// already `index`, so the guard only has to avoid throwing before it renders.
const INDEX_CALL: &str = "window.__skiff_set_view && window.__skiff_set_view(\"index\")";

/// `Alt+a`: the console's surfaces as a prefilled `console ` line in the omnibar, from whatever page
/// the reader is on. Nothing here knows their names — the console is the one thing that does.
const CONSOLE_OMNIBAR_CALL: &str = "window.__skiff_omnibar && window.__skiff_omnibar(\"console\")";

fn menu(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    begin_session(browser.identifier());
    frame.execute_java_script(Some(&CefString::from(CONSOLE_OMNIBAR_CALL)), None, 0);
    true
}

/// The page's report on its focus (`/editable`). Answers with what the window now holds, so a report can
/// be seen to have landed.
pub fn set_editable(browser_id: i32, value: bool) -> bool {
    set_editable_flag(browser_id, value)
}

fn step_tab(browser: Option<&mut Browser>, by: isize) -> bool {
    match browser.and_then(|b| strip_of(b)) {
        Some(strip) => {
            strip.step(by);
            true
        }
        None => false,
    }
}

/// The page says its hint session ended (a link was taken, or Escape).
pub fn hint_done(browser_id: i32) {
    set_session_open(browser_id, false);
}

/// Tell the daemon about this browser's page. The target id is CEF's own browser identifier: unique
/// inside the process, stable for the life of the browser, and the only name a tab has here.
fn report(
    browser: &Browser,
    verb: &str,
    more: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> String {
    let mut body = serde_json::Map::new();
    body.insert("verb".into(), json!(verb));
    body.insert(
        "target_id".into(),
        json!(format!("w{}", browser.identifier())),
    );
    more(&mut body);
    // The answer matters for `/page_open`: it is the only place the row's id arrives, and a window that
    // cannot name its pages cannot be asked to focus one.
    crate::ipc::tell(&Value::Object(body).to_string())
}

/// The page id in a `/page_open` answer, if it has one (`{"skipped": …}` has not).
fn opened_page(answer: &str) -> Option<u64> {
    serde_json::from_str::<Value>(answer)
        .ok()?
        .get("page_id")?
        .as_u64()
}

/// A window of its own with `url` as its tab: the new sidecar instance (or main when no window
/// exists). A page already live elsewhere is raised rather than duplicated.
pub fn open_sidecar(url: &str, page_id: Option<u64>, opener: &str) -> bool {
    let known = if page_id.is_none() {
        page_for_url(url)
    } else {
        None
    };
    if let Some(pid) = known
        && focus_live_page(pid)
    {
        return true;
    }
    let target = page_id.or(known);
    let opener = if known.is_some() { "" } else { opener };
    if let Some(pid) = target
        && let Some((strip, index, _browser)) = live_page(pid)
    {
        strip.show(index);
        raise_strip(&strip);
        strip.publish();
        return true;
    }
    open_window_for_opener(url, target, opener)
}

/// A window opened because it is needed: main when no window exists, else the next free sidecar
/// number, with `url` as its first tab. `page_id` is the row the new pane is reviving, if any.
pub fn open_window_for(url: &str, page_id: Option<u64>) -> bool {
    open_window_for_opener(url, page_id, "")
}

fn open_window_for_opener(url: &str, page_id: Option<u64>, opener: &str) -> bool {
    let instance = if main_strip().is_none() {
        Some(0)
    } else {
        None
    };
    open_window_with(
        &[(url.to_string(), page_id)],
        instance == Some(0),
        instance,
        opener,
    )
}

/// Find the live pane showing `page_id`: its strip, tab index, and browser.
fn live_page(page_id: u64) -> Option<(Rc<Strip>, usize, Browser)> {
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            for (index, tab) in tabs.iter().enumerate() {
                if tab.pane.page_id.get() == page_id
                    && let Some(browser) = tab.browser()
                {
                    return Some((strip.clone(), index, browser));
                }
            }
        }
        None
    })
}

/// The strip of window instance `n` (`0` = main, `N` = sidecar N).
fn instance_strip(n: u32) -> Option<Rc<Strip>> {
    STRIPS.with(|strips| {
        strips
            .borrow()
            .iter()
            .find(|strip| strip.instance.get() == n)
            .cloned()
    })
}

fn main_strip() -> Option<Rc<Strip>> {
    instance_strip(0)
}

/// The smallest positive sidecar number not used by a live window.
fn next_sidecar_instance() -> u32 {
    let used: Vec<u32> = STRIPS.with(|strips| {
        strips
            .borrow()
            .iter()
            .map(|strip| strip.instance.get())
            .collect()
    });
    let mut n = 1u32;
    while used.contains(&n) {
        n += 1;
    }
    n
}

/// Move the page this browser shows to window instance `target` (0 = main, N = sidecar N). The old
/// browser closes without reporting `/page_close` — the row stays live — and `do_close` hands the page
/// to the target instance (creating sidecar N when it does not exist). No-op when already there, and
/// refused on the console.
fn move_page(browser: &Browser, target: u32) -> bool {
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    if strip.on_console() || strip.instance.get() == target {
        return false;
    }
    let id = browser.identifier();
    let (page_id, url) = {
        let tabs = strip.tabs.borrow();
        let Some(tab) = tabs.iter().find(|tab| tab.holds(id)) else {
            return false;
        };
        (tab.pane.page_id.get(), tab.url().to_string())
    };
    if page_id == 0 {
        return false;
    }
    MOVING.with(|m| {
        m.borrow_mut().push(MoveRequest {
            page_id,
            url,
            instance: target,
        })
    });
    let _ = browser.host().map(|h| h.try_close_browser());
    true
}

/// Put a page into instance `instance`, creating sidecar N (or main) when it does not exist yet.
fn place_in_instance(instance: u32, url: &str, page_id: u64, opener: &str) -> bool {
    if let Some(strip) = instance_strip(instance) {
        let made = strip.open_with_opener(url, true, page_id, opener).is_some();
        strip.publish();
        if made {
            raise_strip(&strip);
        }
        return made;
    }
    open_window_with(
        &[(url.to_string(), Some(page_id))],
        instance == 0,
        Some(instance),
        opener,
    )
}

/// `/open_in`: open a link (or a row) in a chosen window instance.
///
/// With a `page_id`: a row already live elsewhere is focused — or, when the digit was explicit and it
/// lives in another instance, **moved** there; a closed row opens in the target instance (creating the
/// sidecar by that number when absent). A link without a row: into the caller's own instance it
/// navigates in place (a console tab opens a tab instead), and into another instance it becomes a new
/// foreground tab there, raising that window.
pub fn open_in(
    browser: Option<&Browser>,
    instance: u32,
    url: &str,
    page_id: Option<u64>,
    explicit: bool,
) -> String {
    if let Some(pid) = page_id {
        if let Some((live_strip, _index, live_browser)) = live_page(pid) {
            if explicit && live_strip.instance.get() != instance {
                if move_page(&live_browser, instance) {
                    return json!({ "ok": true, "moved": pid, "instance": instance }).to_string();
                }
                return json!({ "ok": false, "err": "could not move this page" }).to_string();
            }
            return focus_target(&format!("w{}", live_browser.identifier()));
        }
        let opener = browser.map(opener_of).unwrap_or_default();
        return if place_in_instance(instance, url, pid, &opener) {
            json!({ "ok": true, "opened": pid, "instance": instance }).to_string()
        } else {
            json!({ "ok": false, "err": "could not open this page" }).to_string()
        };
    }
    let _ = explicit;
    // A link the list already holds is not opened twice: it goes to that row (focus the live tab,
    // else revive the row with its own id) instead of navigating this tab or minting a second row.
    if let Some(pid) = page_for_url(url) {
        if focus_live_page(pid) {
            return json!({ "ok": true, "focused": pid }).to_string();
        }
        return if place_in_instance(instance, url, pid, "") {
            json!({ "ok": true, "opened": pid, "instance": instance }).to_string()
        } else {
            json!({ "ok": false, "err": "could not open this page" }).to_string()
        };
    }
    let opener = browser.map(opener_of).unwrap_or_default();
    if let Some(strip) = browser.and_then(strip_of)
        && strip.instance.get() == instance
    {
        let anchored = strip.on_console()
            || browser.is_some_and(|b| !showing_error_page(b) && page_is_pinned(b));
        if anchored {
            let made = strip.open_with_opener(url, true, 0, &opener).is_some();
            if made {
                strip.publish();
            }
            return json!({ "ok": made, "tab": true }).to_string();
        }
        if let Some(frame) = browser.and_then(|b| b.main_frame()) {
            let target = crate::reader::capture_url(url);
            let target = CefString::from(target.as_str());
            frame.load_url(Some(&target));
            return json!({ "ok": true, "navigated": true }).to_string();
        }
    }
    if place_in_instance(instance, url, 0, &opener) {
        json!({ "ok": true, "opened": instance }).to_string()
    } else {
        json!({ "ok": false, "err": format!("could not open a tab in instance {instance}") })
            .to_string()
    }
}

/// How long a control request may wait for CEF's UI thread before the answer is "no window, and here is
/// why". Generous next to a window's 400 ms: what this catches is a process that is not running a
/// message loop at all, which is exactly the case a caller must not read as success.
const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

// A window asked for over the control socket: `/window_open` from `skiffd window <url>`.
//
// The request arrives on the socket's own thread, and a window may only be made on CEF's UI thread — so
// it is posted, and the answer travels back down a channel. Posting is what makes "the window exists" and
// "the request was answered" the same moment: the task runs after `window_create_top_level` has returned,
// and not before.
wrap_task! {
    struct Open {
        url: String,
        page_id: Option<u64>,
        tab: bool,
        reply: std::sync::mpsc::Sender<Value>,
    }

    impl Task {
        fn execute(&self) {
            let made = if self.tab {
                open_tab_or_window(&self.url, self.page_id)
            } else {
                open_sidecar(&self.url, self.page_id, "")
            };
            let answer = if made {
                json!({ "ok": true, "url": self.url, "windows": live_windows(), "tab": self.tab })
            } else {
                json!({ "ok": false, "err": format!("CEF made no window for {:?}", self.url) })
            };
            // A closed channel means the socket that asked is already gone; the window is still there,
            // which is the outcome that matters.
            if self.reply.send(answer).is_err() {
                crate::trace("no one is waiting for this window any more");
            }
        }
    }
}

/// Open a window for a request from the control socket, from any thread: post to the UI thread and wait
/// for its answer. Blocks the *calling* thread only, which is one connection's.
///
/// A path arrives here unresolved when the caller is an external program (`skiff <path>`, the
/// desktop file opener): the browser process owns `$HOME`, so the local-path rule sits at this
/// boundary for every window/tab a control request opens.
pub fn open_on_ui(url: &str, page_id: Option<u64>, tab: bool) -> Value {
    let url = resolve_url_if_local(url);
    let (reply, answer) = std::sync::mpsc::channel();
    let mut task = Open::new(url.clone(), page_id, tab, reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    match answer.recv_timeout(OPEN_TIMEOUT) {
        Ok(answer) => answer,
        Err(_) => json!({
            "ok": false,
            "err": format!("the browser process did not make a window for {url:?} within {:?}", OPEN_TIMEOUT),
        }),
    }
}

/// A tab in the window this browser belongs to. Called from the page (a hint taken with `Shift`), so it
/// arrives knowing which browser asked.
pub fn open_tab_at(browser: Option<&Browser>, url: &str, foreground: bool, page_id: Option<u64>) {
    let opener = browser.map(opener_of).unwrap_or_default();
    // A link the list already holds goes to its row, not into a second copy.
    let known = if page_id.is_none() {
        page_for_url(url)
    } else {
        None
    };
    if let Some(pid) = known
        && focus_live_page(pid)
    {
        return;
    }
    let target = page_id.or(known);
    match browser.and_then(strip_of) {
        Some(strip) => {
            let opener = if known.is_some() { "" } else { opener.as_str() };
            strip.open_with_opener(url, foreground, target.unwrap_or(0), opener);
            strip.publish();
        }
        // A page outside any strip is a lone window; it gains no tabs, so a tab request there is a
        // window request rather than nothing.
        None => {
            let opener = if known.is_some() { "" } else { opener.as_str() };
            open_window_for_opener(url, target, opener);
        }
    }
}

/// The strip a frame names by its daemon registration id (`w1`, `w2`, …).
fn strip_by_registration(id: &str) -> Option<Rc<Strip>> {
    STRIPS.with(|strips| {
        strips
            .borrow()
            .iter()
            .find(|strip| strip.registration.borrow().as_deref() == Some(id))
            .cloned()
    })
}

/// Open a tab in the window registered as `window_id`; a frame from `/reopen` or `/focus_page` names
/// the console's window so an index click becomes a new tab there. A missing strip (a stale
/// registration) falls back to a new window so the row still opens rather than doing nothing.
pub fn open_tab_in_window(
    window_id: &str,
    url: &str,
    page_id: Option<u64>,
    foreground: bool,
) -> bool {
    let known = if page_id.is_none() {
        page_for_url(url)
    } else {
        None
    };
    if let Some(pid) = known
        && focus_live_page(pid)
    {
        return true;
    }
    let target = page_id.or(known);
    if let Some(strip) = strip_by_registration(window_id) {
        let made = strip.open(url, foreground, target.unwrap_or(0)).is_some();
        if made {
            strip.publish();
        }
        return made;
    }
    open_window_for(url, target)
}

/// The window an external open should join: the focused one, else main, else the first. An external
/// tool has no browser of its own to ask.
fn current_strip() -> Option<Rc<Strip>> {
    STRIPS.with(|strips| {
        let strips = strips.borrow();
        strips
            .iter()
            .find(|strip| strip.focused.get())
            .or_else(|| strips.iter().find(|strip| strip.instance.get() == 0))
            .or_else(|| strips.first())
            .cloned()
    })
}

/// Open a url as a new tab in the current window, or make a window when none exists. This is what an
/// external open (`skiffd window <url>`, `ensure_window`) asks for.
pub fn open_tab_or_window(url: &str, page_id: Option<u64>) -> bool {
    let known = if page_id.is_none() {
        page_for_url(url)
    } else {
        None
    };
    if let Some(pid) = known
        && focus_live_page(pid)
    {
        return true;
    }
    let target = page_id.or(known);
    if let Some(strip) = current_strip() {
        let made = strip.open(url, true, target.unwrap_or(0)).is_some();
        if made {
            strip.publish();
        }
        return made;
    }
    open_window_for(url, target)
}

/// The page shown when a load fails, as a `data:` URL so it needs no scheme handler yet.
fn error_page(failed: &str, text: &str, code: Errorcode) -> String {
    let hints = error_hints();
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>{text}</title>\
         <body style=\"background:#101418;color:#e8eef6;font:16px sans-serif;padding:48px\">\
         <h1 style=\"font-size:28px;font-weight:600\">{text}</h1>\
         <p style=\"opacity:.75;word-break:break-all\">{failed}</p>\
         <p style=\"opacity:.5\">{code:?}</p>\
         {hints}</body>",
        text = escape(text),
        failed = escape(failed),
    );
    let mut url = String::from("data:text/html;charset=utf-8,");
    for byte in html.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// The action hints the error page prints, with the keys currently bound to reload and close.
fn error_hints() -> String {
    let reload = action_key_labels("reload").join(" / ");
    let close = action_key_labels("close").join(" / ");
    let mut hints = String::new();
    if !reload.is_empty() {
        hints.push_str(&format!(
            "<p style=\"opacity:.5;margin-top:32px\">{}</p>",
            escape(&format!("{reload} reloads this page"))
        ));
    }
    if !close.is_empty() {
        let margin = if reload.is_empty() { 32 } else { 8 };
        hints.push_str(&format!(
            "<p style=\"opacity:.5;margin-top:{margin}px\">{}</p>",
            escape(&format!("{close} closes this page"))
        ));
    }
    hints
}

/// The keys an action answers to right now: the installed keymap, or the defaults before `/config`
/// arrives. The error page prints these, so a rebound reload/close shows its configured key.
fn action_key_labels(action: &str) -> Vec<String> {
    KEYMAP.with(|slot| {
        let map = slot.borrow();
        let Some(map) = map.as_ref() else {
            return default_key_labels(action);
        };
        let keys: Vec<String> = map
            .iter()
            .filter(|(_, name)| *name == action)
            .map(|((key, alt), _)| key_label(*key, *alt))
            .collect();
        if keys.is_empty() {
            default_key_labels(action)
        } else {
            keys
        }
    })
}

fn default_key_labels(action: &str) -> Vec<String> {
    skiff_keys::DEFAULTS
        .iter()
        .find(|b| b.action == action)
        .map(|b| b.keys.iter().map(|k| (*k).to_string()).collect())
        .unwrap_or_default()
}

fn key_label(key: u8, alt: bool) -> String {
    let mut label = String::new();
    if alt {
        label.push_str("Alt+");
    }
    match key {
        b' ' => label.push_str("Space"),
        _ if key.is_ascii_graphic() => label.push(key as char),
        _ => label.push_str(&format!("#{key}")),
    }
    label
}

/// Remember which address failed so `f` can retry it rather than reloading the error document.
fn remember_failed_url(browser: &Browser, failed: &str) {
    let Some(strip) = strip_of(browser) else {
        return;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id)) {
        *pane.failed_url.borrow_mut() = Some(failed.to_string());
    }
}

fn take_failed_url(browser: &Browser) -> Option<String> {
    let strip = strip_of(browser)?;
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    let pane = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id))?;
    pane.failed_url.borrow_mut().take()
}

fn clear_failed_url(browser: &Browser) {
    let Some(strip) = strip_of(browser) else {
        return;
    };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().map(|tab| &tab.pane).find(|pane| pane.has(id)) {
        pane.failed_url.borrow_mut().take();
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// One keypress worth of scrolling: the move the table named, carried out by the page.
///
/// JavaScript rather than a synthesized key event, and in the page rather than here: `scroll.js` is the
/// only code that knows what this document's line height is, and it is also the code that draws the
/// scrollbar — one place for both, so a key and a drag cannot disagree about where the page is.
fn scroll(browser: Option<&mut Browser>, mv: Move) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else {
        return false;
    };
    let code = CefString::from(mv.call().as_str());
    frame.execute_java_script(Some(&code), None, 0);
    true
}

/// `w`/`r`: the page's own history. CEF's calls rather than `history.go` in the page, because the two
/// are the same thing to the reader and the browser's version still works on a page that failed to load.
fn history(browser: Option<&mut Browser>, by: i32) -> bool {
    let Some(browser) = browser else { return false };
    match by {
        0 => return false,
        n if n < 0 => browser.go_back(),
        _ => browser.go_forward(),
    }
    true
}

/// `f`: reload the page you are looking at. `bypass_cache` stays off, as it does in every browser whose
/// reload is not a developer tool. On our error page the browser is showing a `data:` document, so
/// reload goes back to the address whose load failed instead of re-displaying the error.
fn reload(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let current = frame_url_of(browser);
    let on_error = current.starts_with("data:text/html");
    let saved = take_failed_url(browser).filter(|url| !url.trim().is_empty());
    // An error page restored from an old stored `data:` row has no failed_url; recover the address
    // printed in the error document, or the last main-frame address this pane attempted, so `f`
    // retries the page instead of reloading the error document.
    let target = if on_error {
        saved
            .or_else(|| error_page_failed_url(&current))
            .or_else(|| last_url_of(browser))
    } else {
        saved
    };
    if let Some(url) = target {
        let Some(frame) = browser.main_frame() else {
            return false;
        };
        let target = CefString::from(url.as_str());
        frame.load_url(Some(&target));
        return true;
    }
    browser.reload();
    true
}

/// Pull the failed address back out of one of our `data:text/html` error documents. The page
/// escapes it and the data URL percent-encodes the whole document; the row marked `.75` is the URL.
fn error_page_failed_url(url: &str) -> Option<String> {
    let payload = url.strip_prefix("data:text/html;charset=utf-8,")?;
    let raw = payload.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(byte) = u8::from_str_radix(&payload[i + 1..i + 3], 16)
        {
            decoded.push(byte);
            i += 3;
            continue;
        }
        decoded.push(raw[i]);
        i += 1;
    }
    let html = String::from_utf8_lossy(&decoded);
    let marker = "word-break:break-all\">";
    let start = html.find(marker)? + marker.len();
    let end = html[start..].find('<')? + start;
    let failed = html[start..end]
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    if failed.starts_with("http://") || failed.starts_with("https://") {
        Some(failed)
    } else {
        None
    }
}

/// Put the typed window-instance digit (or an empty string) in the page's status bar. The status
/// bar clears it on its own after the sequence window, so a digit whose next key never came does
/// not outlive its moment.
fn show_prefix(browser: &mut Option<&mut Browser>, text: &str) {
    let code = format!(
        "window.__skiff_prefix && window.__skiff_prefix({})",
        serde_json::json!(text)
    );
    if let Some(frame) = browser.as_deref_mut().and_then(|b| b.main_frame()) {
        frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
    }
}

/// Run a script in the page. For the calls that are one page function and nothing else — `i` and `m` —
/// so neither grows a handler of its own.
fn call(browser: Option<&mut Browser>, code: &str) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else {
        return false;
    };
    frame.execute_java_script(Some(&CefString::from(code)), None, 0);
    true
}

/// The page row and url a browser is showing (0 / "" for the console or an unknown tab).
fn browser_page(browser: &Browser) -> (u64, String) {
    let id = browser.identifier();
    strip_of(browser)
        .and_then(|strip| {
            let tabs = strip.tabs.borrow();
            tabs.iter()
                .find(|tab| tab.holds(id))
                .map(|tab| (tab.pane.page_id.get(), tab.url().to_string()))
        })
        .unwrap_or((0, String::new()))
}

/// Show a one-line message in the page's status bar when the page has one.
fn flash_page(browser: Option<&mut Browser>, text: &str) {
    let code = format!(
        "window.__skiff_message && window.__skiff_message({})",
        crate::ipc::js_literal(text)
    );
    let _ = call(browser, &code);
}

/// `v`: toggle between the captured markdown reader view and the original page.
///
/// On a captured-markdown view the original url is loaded directly (the row's url, so the row stays
/// the same); on a web page that has captured markdown the reader view is loaded. A page without
/// captured markdown does nothing beyond swallowing the key.
fn toggle_md(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let current = browser
        .main_frame()
        .map(|f| crate::ipc::userfree_to_string(&f.url()))
        .unwrap_or_default();
    if crate::reader::page_id_of_view(&current).is_some() {
        if let Some(original) = crate::reader::document_url_of_reader(&current)
            && !original.is_empty()
            && let Some(frame) = browser.main_frame()
        {
            frame.load_url(Some(&CefString::from(original.as_str())));
        }
        return true;
    }
    if !(current.starts_with("http://") || current.starts_with("https://")) {
        return true;
    }
    let (page_id, _) = browser_page(browser);
    if let Some(info) = daemon_md_info(page_id, &current) {
        let view = crate::reader::open_page_md(
            info.page_id,
            &current,
            std::path::Path::new(&info.path),
            &info.title,
        );
        if let Some(frame) = browser.main_frame() {
            frame.load_url(Some(&CefString::from(view.as_str())));
        }
    }
    true
}

// The folder dialog's answer for `m`: copy the page's markdown and images into the chosen
// directory (`/page_md_save_as`).
wrap_run_file_dialog_callback! {
    struct SaveMdDir {
        page_id: u64,
    }

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let Some(list) = file_paths else { return };
            if string_list_size(Some(list)) == 0 {
                return;
            }
            let mut value = CefString::from("");
            if string_list_value(Some(list), 0, Some(&mut value)) == 0 {
                return;
            }
            let dir = value.to_string();
            if dir.is_empty() {
                return;
            }
            let request = json!({
                "verb": "/page_md_save_as",
                "page_id": self.page_id,
                "dir": dir,
            })
            .to_string();
            let answer = crate::ipc::daemon(&request);
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&answer)
                && value.get("ok").and_then(serde_json::Value::as_bool) == Some(false)
            {
                crate::trace(&format!("save-as failed: {answer}"));
            }
        }
    }
}

/// `m`: choose a directory and copy the page's captured `index.md` + `assets/` there. A page that
/// has not been captured yet says so instead of writing a half export.
fn export_md_dialog(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let (mut page_id, url) = browser_page(browser);
    let info = if page_id == 0 {
        if url.is_empty() {
            None
        } else {
            daemon_md_info(0, &url)
        }
    } else {
        daemon_md_info(page_id, &url)
    };
    let Some(info) = info else {
        flash_page(Some(browser), "no markdown captured yet");
        return true;
    };
    page_id = info.page_id;
    let Some(host) = browser.host() else {
        return false;
    };
    let title = CefString::from("save page markdown (choose a directory)");
    let home = std::env::var("HOME").unwrap_or_default();
    let default_path = CefString::from(home.as_str());
    let mut callback = SaveMdDir::new(page_id);
    host.run_file_dialog(
        FileDialogMode::OPEN_FOLDER,
        Some(&title),
        Some(&default_path),
        None,
        Some(&mut callback),
    );
    true
}

/// The second key of a `y` sequence, if one is waiting and this key is one of its entries.
///
/// The wait ends on the next keypress whatever that key is: a sequence is a prefix, not a mode, so a key
/// that is not part of it acts as if the `y` had never been pressed.
fn waiting_yank(browser: i32, key: u8) -> Option<Yank> {
    let since = sequence_take(browser)?;
    if since.elapsed() > sequence_wait() {
        return None;
    }
    yank(key)
}

fn start_sequence(browser: i32) {
    SEQUENCE_AT.with(|map| {
        map.borrow_mut()
            .insert(browser, std::time::Instant::now());
    });
}

fn sequence_take(browser: i32) -> Option<std::time::Instant> {
    SEQUENCE_AT.with(|map| map.borrow_mut().remove(&browser))
}

fn sequence_is_open(browser: i32) -> bool {
    SEQUENCE_AT.with(|map| map.borrow().contains_key(&browser))
}

/// Open the `y` continuation menu and remember when the sequence started. The browser process owns
/// the keyboard state; the page only draws the allowed next keys the browser sends it.
fn begin_yank(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    start_sequence(browser.identifier());
    let wait = sequence_wait().as_millis() as u64;
    let menu = json!({
        "prefix": "y",
        "items": yank_menu_items(),
        "timeout": wait,
    })
    .to_string();
    let code = format!(
        "window.__skiff_sequence && window.__skiff_sequence(JSON.parse({}))",
        crate::ipc::js_literal(&menu)
    );
    call(Some(browser), &code)
}

/// Hide the page's sequence menu. The browser process clears its own waiting state separately.
fn clear_sequence(browser: &mut Browser) {
    call(Some(browser), "window.__skiff_sequence_clear && window.__skiff_sequence_clear()");
}

/// Write the page's address, title, or captured markdown path to the clipboard.
///
/// The clipboard is an OS service, so the browser process asks the `Desktop` seam (`skiffd::os`):
/// `wl-copy`/`xclip`/`xsel` on Linux, `clip.exe` on Windows. A page-side copy cannot carry this:
/// `navigator.clipboard` needs an activation in the renderer that never saw the key, `execCommand`
/// refuses unfocused or hidden documents, and a strict-CSP page may refuse the injected script.
/// The page-side textarea+`execCommand` path stays as the fallback when no backend answers.
fn yank_now(browser: Option<&mut Browser>, what: Yank) -> bool {
    let Some(browser) = browser else { return false };
    let label = match what {
        Yank::Url => "url",
        Yank::Title => "title",
        Yank::MdPath => "markdown path",
    };
    let current = browser
        .main_frame()
        .map(|frame| crate::ipc::userfree_to_string(&frame.url()))
        .unwrap_or_default();
    // A reader view (captured markdown, PDF, EPUB) shows a skiff://reader/?doc=… url; its original
    // document address is the url a reader means when copying the page's url.
    let original = crate::reader::document_url_of_reader(&current).unwrap_or_else(|| current.clone());
    let text = match what {
        Yank::Url => original,
        Yank::Title => {
            let title = strip_of(&*browser)
                .and_then(|strip| {
                    let index = strip.index_of(&*browser)?;
                    let tabs = strip.tabs.borrow();
                    tabs.get(index).map(|tab| tab.pane.title.borrow().clone())
                })
                .unwrap_or_default();
            if title.is_empty() {
                original
            } else {
                title
            }
        }
        Yank::MdPath => {
            let info = if let Some(page_id) = crate::reader::page_id_of_view(&current) {
                daemon_md_info(page_id, &original)
            } else {
                let (page_id, url) = browser_page(browser);
                daemon_md_info(page_id, &url)
            };
            match info {
                Some(info) => info.path,
                None => {
                    flash_page(Some(browser), "no markdown captured yet");
                    return true;
                }
            }
        }
    };
    if text.is_empty() {
        return false;
    }
    if let Some(desktop) = DESKTOP.get() {
        match desktop.clipboard(&text) {
            Ok(()) => {
                let message = serde_json::to_string(&format!("copied {label}: {text}"))
                    .unwrap_or_else(|_| "\"copied\"".to_string());
                let code = format!("window.__skiff_message && window.__skiff_message({message})");
                call(Some(browser), &code);
                return true;
            }
            Err(e) => crate::trace(&format!("clipboard: {e}")),
        }
    }
    let value = crate::ipc::js_literal(&text);
    let message = crate::ipc::js_literal(&format!("copied {label}: {text}"));
    let code = format!(
        "(() => {{ const text = {value}; const el = document.createElement('textarea'); el.value = text; \
el.style.cssText = 'position:fixed;top:0;left:0;opacity:0'; \
document.body.appendChild(el); el.select(); document.execCommand('copy'); el.remove(); \
window.__skiff_message && window.__skiff_message({message}) }})()"
    );
    call(Some(browser), &code)
}

/// `z`: close the tab you are looking at — not the window you are looking at it in.
///
/// The window closes when no tab is left (ADR-0006), so one key is enough for both shapes and a page
/// never costs a window's worth of pages. The tab itself is removed in the life-span handler's
/// `do_close` (CEF's Alloy close callback; returning false there would make CEF forward the close to
/// the top-level window and kill the whole strip). A page the reader closed is also forgotten from
/// the session there; a page that went down with its window was open until the end.
fn close(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    close_browser(browser, true)
}

/// Capital `Z`: close the tab and report the close as not-a-read.
fn close_without_reading(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    close_browser(browser, false)
}

/// Keep a closed page's row id and address for capital `X`. Bounded: the recent close history is a
/// convenience, not a second session store.
fn remember_closed(page_id: u64, url: &str) {
    if page_id == 0 || url.is_empty() {
        return;
    }
    CLOSED.with(|stack| {
        let mut stack = stack.borrow_mut();
        stack.push((page_id, url.to_string()));
        let len = stack.len();
        if len > 32 {
            stack.drain(0..len - 32);
        }
    });
}

/// Pop the most recently closed page from the restore stack.
fn take_closed() -> Option<(u64, String)> {
    CLOSED.with(|stack| stack.borrow_mut().pop())
}

/// Capital `X`: reopen the most recently closed page in this window; pressing it again walks
/// backwards through the close order. A page already live somewhere is focused instead.
fn restore_closed(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    let Some((page_id, url)) = take_closed() else {
        flash_page(Some(browser), "no closed page to restore");
        return false;
    };
    if focus_live_page(page_id) {
        return true;
    }
    if strip.open_with_opener(&url, true, page_id, "").is_some() {
        strip.publish();
        return true;
    }
    remember_closed(page_id, &url);
    flash_page(Some(browser), "could not restore closed page");
    false
}

/// Close the page this browser shows — `z`/`:q` mark it read (`mark_read`), capital `Z` does not.
fn close_browser(browser: &Browser, mark_read: bool) -> bool {
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    // The console is a tab like any other, except `z` / `:q` never closes it. Every other tab closes
    // tab by tab; the window goes with its last tab.
    if strip.on_console() {
        return false;
    }
    let id = browser.identifier();
    // CEF runs do_close asynchronously, so the intent has to live on the pane until then.
    if let Some(pane) = strip
        .tabs
        .borrow()
        .iter()
        .map(|tab| &tab.pane)
        .find(|pane| pane.has(id))
    {
        pane.close_unread.set(!mark_read)
    }
    // `try_close_browser` can refuse (a page that will not let go of its tab): the window must only go
    // when the tab actually did, or `z` would take a window and leave the page it could not close.
    // Our Alloy `do_close` detaches the browser and removes its tab synchronously; `closed` is the
    // honest post-condition (the tab is gone), not whatever the return code happens to say.
    let _ = browser.host().map(|h| h.try_close_browser());
    !strip.tabs.borrow().iter().any(|tab| tab.holds(id))
}

/// `/close_self`: the omnibar's `q` command (same act as `z`: close and mark read).
pub fn close_self(browser: Option<&Browser>) -> String {
    let ok = browser.is_some_and(|b| close_browser(b, true));
    json!({ "ok": ok, "closed": ok }).to_string()
}

/// `/close_page`: close the browser showing `page_id` from the index square. A store row is not a
/// tab: closing the row alone left the tab (and its active mark) alive. This is the browser half of
/// the console's `/close`; the tab's own `do_close` reports `/page_close` and updates the strip.
pub fn close_page_by_id(page_id: u64) -> String {
    let hit = STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            for tab in tabs.iter() {
                if tab.pane.page_id.get() == page_id
                    && let Some(browser) = tab.browser()
                {
                    return Some(browser);
                }
            }
        }
        None
    });
    let Some(browser) = hit else {
        return json!({ "ok": false, "page_id": page_id, "err": "no window holds this page" })
            .to_string();
    };
    let ok = close_browser(&browser, true);
    json!({ "ok": ok, "page_id": page_id, "closed": ok }).to_string()
}

/// Whether closing a tab takes its window with it: only when the strip has no tabs left.
///
/// `remaining` is the count after the close. The console tab is never closed by `z`, so a window that
/// holds one stays until the window manager closes it.
pub fn closes_window(remaining: usize) -> bool {
    remaining == 0
}

/// Whether the tab at `url` may be closed at all. The console may not: `z` on the console does
/// nothing; closing the index tab is the window manager's job (or closing the whole window).
pub fn closable(url: &str) -> bool {
    !url.starts_with(CONSOLE)
}

wrap_display_handler! {
    struct Chrome {
        window: WindowSlot,
        instance: Rc<Cell<u32>>,
    }

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(title) = title else { return };
            // The title of our `data:text/html` error document is the error code, not the page's
            // title: ignore it so the row keeps its real title.
            if let Some(browser) = browser.as_ref()
                && let Some(frame) = browser.main_frame()
                    && crate::ipc::userfree_to_string(&frame.url()).starts_with("data:text/html") {
                        return;
                    }
            let feed_view = browser
                .as_ref()
                .and_then(|browser| browser.main_frame())
                .map(|frame| {
                    crate::ipc::userfree_to_string(&frame.url())
                        .starts_with(crate::feed::PREFIX)
                })
                .unwrap_or(false);
            // The window's title is the visible tab's title. A background tab announcing one must not
            // rename the window its neighbour is showing.
            if let Some(browser) = browser.as_ref() {
                let mut page_id = 0u64;
                if let Some(strip) = strip_of(browser) {
                    if let Some(index) = strip.index_of(browser) {
                        let id = browser.identifier();
                        let tabs = strip.tabs.borrow();
                        if let Some(tab) = tabs.get(index)
                            && tab.pane.has(id) {
                                *tab.pane.title.borrow_mut() = title.to_string();
                                page_id = tab.pane.page_id.get();
                            }
                    }
                    strip.notify();
                    if strip.index_of(browser) == Some(strip.active.get())
                        && let Some(window) = self.window.borrow().as_ref() {
                            let page = title.to_string();
                            let line = CefString::from(
                                window_title(&page, self.instance.get()).as_str(),
                            );
                            window.set_title(Some(&line));
                        }
                }
                // Every tab reports its title, not only the visible one: the index names every
                // page, and a background tab (restored, opened beside) was keeping whatever
                // placeholder title its first navigation carried -- usually the host name.
                // A feed view's title is the page row's own title (the feed title from the fetch), so
                // the shell's placeholder `feed` must not overwrite it in the store.
                if !feed_view {
                    report(browser, "/page_title", |body| {
                        body.insert("title".into(), json!(title.to_string()));
                        if page_id != 0 {
                            body.insert("page_id".into(), json!(page_id));
                        }
                    });
                }
            }
        }

        // `on_status_message` stays unimplemented on purpose: a browser with nothing to say has no
        // status bar, which is the whole point of the frameless window (ADR-0001).
    }
}

wrap_load_handler! {
    struct Page;

    impl LoadHandler {
        fn on_load_start(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            // Neither claim outlives the page that made it: a hint session was drawn on it, and a
            // focused field was in it — the next document reports its own focus, but the key that
            // arrives first would be a key stolen from it. Only the browser that navigated resets:
            // a subframe loading in another tab must not clear the reader's current page.
            let (Some(browser), Some(frame)) = (browser, frame) else { return };
            if frame.is_main() != 1 {
                return;
            }
            let browser_id = browser.identifier();
            set_session_open(browser_id, false);
            set_editable_flag(browser_id, false);
            let frame_url = crate::ipc::userfree_to_string(&frame.url());
            // A reader view or feed view is a page: its row and session hold name the real address,
            // never the internal `skiff://reader/…` or `skiff://feed/…` url (ADR-0012, ADR-0013).
            let doc_url = crate::reader::document_url_of_reader(&frame_url)
                .or_else(|| feed_url_of_view(&frame_url));
            let url = doc_url.clone().unwrap_or_else(|| frame_url.clone());
            let is_error_doc = frame_url.starts_with("data:text/html");
            let leaving_error = if is_error_doc {
                mark_error_page(browser, true);
                false
            } else {
                take_error_page(browser)
            };
            // A real navigation means the pane is no longer showing an error page; keep no stale
            // retry target. The error document is itself loaded as a `data:` page and must not clear it.
            if !is_error_doc {
                clear_failed_url(browser);
                if !(frame_url.starts_with("skiff://") && doc_url.is_none()) {
                    remember_last_url(browser, &url);
                }
            }
            // `skiff://` pages are skiff itself — the console and the rail. They are not pages a reader
            // went to, and writing them into the store would put our own chrome in the archive. Our
            // `data:text/html` error document is the same kind of transient: reporting it as
            // `/page_open` minted a fake "ERR_…" page row and moved the pane's page_id onto it, so a
            // later `f` had no failed URL to retry and only reloaded the error document itself.
            if (frame_url.starts_with("skiff://") && doc_url.is_none()) || is_error_doc {
                return;
            }
            if leaving_error {
                detach_pinned_error_row(browser, &url);
            }
            // A load this process was told to make for a row (`/reopen`, restore, or a navigation of a
            // pane that already has a row): name the row by id so the store updates that row rather
            // than looking a page up by url/target and minting a duplicate. A genuinely new tab has
            // page_id 0 and the answer supplies the new id.
            let known_page = strip_of(browser)
                .and_then(|strip| {
                    let id = browser.identifier();
                    let tabs = strip.tabs.borrow();
                    tabs.iter()
                        .map(|tab| &tab.pane)
                        .find(|pane| pane.has(id))
                        .map(|pane| pane.page_id.get())
                })
                .unwrap_or(0);
            let opener_id = strip_of(browser)
                .and_then(|strip| {
                    let id = browser.identifier();
                    let tabs = strip.tabs.borrow();
                    tabs.iter()
                        .map(|tab| &tab.pane)
                        .find(|pane| pane.has(id))
                        .map(|pane| pane.opener_id.clone())
                })
                .unwrap_or_default();
            let answer = report(browser, "/page_open", |body| {
                body.insert("url".into(), json!(url));
                if known_page != 0 {
                    body.insert("page_id".into(), json!(known_page));
                }
                if !opener_id.is_empty() {
                    body.insert("opener_id".into(), json!(opener_id));
                }
            });
            // What this browser is showing, remembered where the inventory report reads it: the daemon
            // names a page by its row, so a window that cannot repeat that id cannot be routed to.
            if let Some(page_id) = opened_page(&answer)
                && let Some(strip) = strip_of(browser)
                && let Some(index) = strip.index_of(browser)
            {
                let id = browser.identifier();
                let showing = {
                    let tabs = strip.tabs.borrow();
                    if let Some(tab) = tabs.get(index) {
                        tab.pane.has(id) && index == strip.active.get()
                    } else {
                        false
                    }
                };
                {
                    let tabs = strip.tabs.borrow();
                    if let Some(tab) = tabs.get(index)
                        && tab.pane.has(id) {
                            tab.pane.page_id.set(page_id);
                        }
                }
                // The page is part of the session from here on, whether or not the window it is in
                // survives the session: the daemon writes the set down, and a closed row does not end it.
                hold_page(&strip, page_id, &url, "");
                strip.publish();
                // A page arriving in the visible pane is what the reader is looking at — unless its
                // window is behind another one in this process.
                if showing && (strip.focused.get() || live_windows() <= 1) {
                    strip.set_active(page_id);
                }
            }
        }

        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            let url = crate::ipc::userfree_to_string(&frame.url());
            // The filter box is not the console's default focus: a fresh load lands on the
            // document, just as a tab switch clears an inherited field focus.
            if url.starts_with(CONSOLE) {
                let code = CefString::from(CONSOLE_BLUR);
                frame.execute_java_script(Some(&code), None, 0);
            }
            // The rail script is installed with the page context, but the first snapshot is pushed
            // here rather than pulled: a freshly loaded page has no state of its own to ask from.
            if let Some(strip) = browser.and_then(|browser| strip_of(browser)) {
                let script = rail_apply_script(&strip);
                let code = CefString::from(script.as_str());
                frame.execute_java_script(Some(&code), None, 0);
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // A subframe (an embedded card, an image) failing is not the page failing: replacing it
            // with our error document put the error page inside the reader's article, and recording
            // its URL in `failed_url` made `f` navigate the whole tab to the subframe. Only the main
            // frame owns the error page and the retry address.
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            // A cancelled navigation (redirect race, tab teardown) is not a failed page.
            if error_code == Errorcode::ABORTED {
                return;
            }
            // mudra showed chromium's error page, which has no keyboard of its own. Here the error is
            // data, drawn in this window: the keyboard handler belongs to the window, not the page, so
            // `z`/`f` keep working on a page that failed to load.
            let text = error_text.map(CefString::to_string).unwrap_or_default();
            let failed = failed_url.map(CefString::to_string).unwrap_or_default();
            println!("load error {error_code:?} {text} — {failed}");
            if let Some(browser) = browser {
                remember_failed_url(browser, &failed);
                mark_error_page(browser, true);
            }
            let page = CefString::from(error_page(&failed, &text, error_code).as_str());
            frame.load_url(Some(&page));
        }
    }
}

/// Which tab index becomes visible after `removed` leaves a strip of `remaining` tabs.
///
/// `z` stays in the reading flow: closing the active tab shows the next tab (the one after it in
/// strip order), or the previous tab when it was the last. Closing a tab left of the active one
/// shifts the active index down; closing one right of it changes nothing. The console is only the
/// fallback when no page tab remains, never the default landing spot.
pub fn next_tab_index(active: usize, removed: usize, remaining: usize) -> usize {
    if remaining == 0 {
        return 0;
    }
    let next = if removed < active {
        active - 1
    } else if removed == active {
        if removed < remaining {
            removed
        } else {
            removed - 1
        }
    } else {
        active
    };
    next.min(remaining - 1)
}

/// The tree relationship of a closing page to the open tabs around it, answered by the daemon's
/// `/page_close_family`. The lists hold open page ids in the caller's strip order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloseFamily {
    pub parent_id: u64,
    pub siblings: Vec<u64>,
    pub parent_siblings: Vec<u64>,
}

fn page_close_family(gone: u64, open: &[u64]) -> CloseFamily {
    if gone == 0 {
        return CloseFamily::default();
    }
    let answer = crate::ipc::daemon(
        &json!({ "verb": "/page_close_family", "page_id": gone, "open": open }).to_string(),
    );
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return CloseFamily::default();
    };
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return CloseFamily::default();
    }
    let ids = |key: &str| -> Vec<u64> {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default()
    };
    CloseFamily {
        parent_id: value.get("parent_id").and_then(Value::as_u64).unwrap_or(0),
        siblings: ids("siblings"),
        parent_siblings: ids("parent_siblings"),
    }
}

/// Among the remaining tabs (`open`, in strip order, `0` for a console/non-row tab), find the tab
/// that the current next-tab rule would pick from `wanted`: the first wanted tab at or after the
/// removed tab's index, or the nearest one before it when none follows.
fn pick_tree_index(removed: usize, open: &[u64], wanted: &[u64]) -> Option<usize> {
    if wanted.is_empty() {
        return None;
    }
    open.iter()
        .enumerate()
        .skip(removed)
        .find(|&(_, id)| wanted.contains(id))
        .map(|(index, _)| index)
        .or_else(|| {
            open.iter()
                .enumerate()
                .take(removed.min(open.len()))
                .rev()
                .find(|&(_, id)| wanted.contains(id))
                .map(|(index, _)| index)
        })
}

/// Which tab index becomes visible after the active tab at `removed` closes.
///
/// `open` is the strip left behind, in strip order. Tree rule: prefer an open sibling of the closed
/// page (picked with the same next-then-previous rule as [`next_tab_index`]); with no open sibling,
/// jump to the parent when it is open, otherwise to an open sibling of the parent; with no tree
/// candidate, fall back to the old strip-order rule. `family` is the daemon's answer for the page.
pub fn close_target_index(removed: usize, open: &[u64], family: &CloseFamily) -> usize {
    if open.is_empty() {
        return 0;
    }
    if let Some(index) = pick_tree_index(removed, open, &family.siblings) {
        return index;
    }
    if family.parent_id != 0 {
        if let Some(index) = open.iter().position(|id| *id == family.parent_id) {
            return index;
        }
        if let Some(index) = pick_tree_index(removed, open, &family.parent_siblings) {
            return index;
        }
    }
    next_tab_index(removed, removed, open.len())
}

/// Remove a browser's tab from its strip and show the neighbour.
///
/// Split out of `on_before_close` because a tab close is initiated by `do_close` (return 1, detach the
/// view, complete the teardown) while a window close reaches `on_before_close` with the tab still there.
fn remove_tab(strip: &Rc<Strip>, id: i32) -> Option<u64> {
    let mut tabs = strip.tabs.borrow_mut();
    let index = tabs.iter().position(|tab| tab.holds(id))?;
    let gone = tabs[index].pane.page_id.get();
    let active = strip.active.get();
    let removed = tabs.remove(index);
    let remaining = tabs.len();
    let fallback = next_tab_index(active, index, remaining);
    let window = strip.window.borrow().is_some();
    let open: Vec<u64> = tabs.iter().map(|tab| tab.pane.page_id.get()).collect();
    drop(tabs);
    // Closing the visible tab lands on its tree neighbour (sibling, parent, parent's sibling) when
    // one is open; a close of a background tab leaves the active tab where it was.
    let next = if active == index && remaining > 0 && gone != 0 {
        let ids: Vec<u64> = open.iter().copied().filter(|id| *id != 0).collect();
        let family = page_close_family(gone, &ids);
        close_target_index(index, &open, &family)
    } else {
        fallback
    };
    strip.active.set(next);
    // Dropping the Tab drops its BrowserView; CEF may call back into the strip synchronously, so
    // the RefCell borrow must be gone first.
    drop(removed);
    forget_recent(gone);
    if gone != 0 && strip.active_page.get() == gone {
        strip.active_page.set(0);
        let code = "window.__skiff_set_active && window.__skiff_set_active(0)".to_string();
        with_console_of(strip, &code);
    }
    if remaining > 0 && window {
        strip.show(next);
    }
    strip.publish();
    Some(gone)
}

/// Bring `strip`'s console/index tab forward, opening one when this window has none.
fn show_console_tab(strip: &Rc<Strip>) -> bool {
    let pos = {
        let tabs = strip.tabs.borrow();
        tabs.iter().position(|tab| tab.url().starts_with(CONSOLE))
    };
    if let Some(index) = pos {
        strip.show(index);
        strip.publish();
        return true;
    }
    let made = strip.open(CONSOLE, true, 0).is_some();
    if made {
        strip.publish();
    }
    made
}

// Hand a page being moved to another window instance to the target once its old browser is gone:
// deferred because a window cannot be created from inside the old browser's DoClose callback.
wrap_task! {
    struct MovePage {
        url: String,
        page_id: u64,
        instance: u32,
    }

    impl Task {
        fn execute(&self) {
            if !place_in_instance(self.instance, &self.url, self.page_id, "") {
                crate::trace(&format!(
                    "could not move page {} to instance {}",
                    self.page_id, self.instance
                ));
            }
        }
    }
}

// Close a window whose last tab has just been removed; deferred so CEF finishes the browser close
// callback first (calling Window::close inside DoClose is ignored/canceled by CEF).
wrap_task! {
    struct CloseEmptyWindow {
        strip: Rc<Strip>,
    }

    impl Task {
        fn execute(&self) {
            if !self.strip.tabs.borrow().is_empty() {
                return;
            }
            if let Some(window) = self.strip.window.borrow().as_ref() {
                window.close();
            }
        }
    }
}

wrap_life_span_handler! {
    struct Life {
        // Where this browser's id is written, for the strip that holds it. See `Pane::id`.
        id: PaneId,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // A page's `target="_blank"` / `window.open` is not a window instance: skiff's windows
            // are main and sidecars, created only by its own keys and verbs. Cancel CEF's default
            // popup (which would be a top-level window no strip, key table or session knows) and
            // open the URL as a new tab of the originating window instead; a background
            // disposition keeps it behind the current tab.
            let Some(browser) = browser else { return 1 };
            let url = target_url.map(|s| s.to_string()).unwrap_or_default();
            if !(url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("skiff://"))
            {
                crate::trace(&format!("popup: dropped {url:?}"));
                return 1;
            }
            let opener = opener_of(browser);
            let Some(strip) = strip_of(browser) else {
                return 1;
            };
            let background = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
            if let Some(pid) = page_for_url(&url) {
                if focus_live_page(pid) {
                    return 1;
                }
                crate::trace(&format!("popup: {url} -> existing row {pid}"));
                strip.open_with_opener(&url, !background, pid, "");
                return 1;
            }
            crate::trace(&format!(
                "popup: {url} -> {} of instance {}",
                if background { "background tab" } else { "tab" },
                strip.instance.get()
            ));
            strip.open_with_opener(&url, !background, 0, &opener);
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            // The browser exists — which is the first moment anybody can name it. `browser_view_create`
            // returns only a view, and CEF makes the browser behind it asynchronously; a strip that
            // learned the id later, from the view, learned nothing while the browser was being destroyed.
            if let Some(browser) = browser.as_ref() {
                self.id.set(browser.identifier());
            }
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            // Alloy's default returns false, which makes CEF forward the close to the top-level
            // window: closing one tab's browser closed the whole window. A tab is not a window:
            // detach its BrowserView from the window, remove the tab from the strip (dropping the
            // view so CEF can finish the browser teardown), report `/page_close`, and return true.
            // The software `z`/last-tab logic in `close()` still decides when the window goes.
            if let Some(browser) = browser {
                let id = browser.identifier();
                if let Some(strip) = strip_of(browser) {
                    let pane = strip
                        .tabs
                        .borrow()
                        .iter()
                        .map(|tab| &tab.pane)
                        .find(|pane| pane.has(id))
                        .map(|pane| (pane.close_unread.get(), View::from(&pane.view)));
                    let (unread, view) = match pane {
                        Some((unread, view)) => (unread, Some(view)),
                        None => (false, None),
                    };
                    if let Some(mut view) = view
                        && let Some(window) = strip.window.borrow().as_ref()
                    {
                        window.remove_child_view(Some(&mut view));
                    }
                    let closed_url = strip.tabs.borrow().iter().find(|tab| tab.pane.has(id)).map(|tab| {
                        let last = tab.pane.last_url.borrow().clone();
                        if last.is_empty() {
                            tab.pane.url.clone()
                        } else {
                            last
                        }
                    });
                    let page_id = remove_tab(&strip, id).unwrap_or(0);
                    // A page being moved to another window instance is not a close: its row stays
                    // live and the session keeps it; the old browser is just being replaced and the
                    // move task puts the page in its target once the tab is gone.
                    let moved = if page_id != 0 {
                        MOVING.with(|m| {
                            let mut list = m.borrow_mut();
                            let at = list.iter().position(|r| r.page_id == page_id)?;
                            Some(list.remove(at))
                        })
                    } else {
                        None
                    };
                    if let Some(moved) = moved {
                        let mut task = MovePage::new(moved.url, page_id, moved.instance);
                        post_delayed_task(ThreadId::UI, Some(&mut task), 0);
                        if closes_window(strip.tabs.borrow().len()) {
                            let mut task = CloseEmptyWindow::new(Rc::clone(&strip));
                            post_delayed_task(ThreadId::UI, Some(&mut task), 0);
                        }
                    } else {
                        if page_id != 0
                            && let Some(url) = closed_url
                        {
                            remember_closed(page_id, &url);
                        }
                        // A page the reader closed while the window stayed is a page the session no
                        // longer holds: `z` says "done with this one". The last tab takes the window
                        // with it — close it on the next UI turn, after CEF has finished this close
                        // callback, and keep the row in the session.
                        if closes_window(strip.tabs.borrow().len()) {
                            let mut task = CloseEmptyWindow::new(Rc::clone(&strip));
                            post_delayed_task(ThreadId::UI, Some(&mut task), 0);
                        } else {
                            forget_held(page_id);
                        }
                        report(browser, "/page_close", |body| {
                            if page_id != 0 {
                                body.insert("page_id".into(), json!(page_id));
                                // Lowercase z/:q and the index square mark read; capital Z marks
                                // unread and falls back to the index only when no page tab remains.
                                body.insert("mark_read".into(), json!(!unread));
                                if unread {
                                    body.insert("mark_unread".into(), json!(true));
                                }
                            }
                        });
                        if unread && !strip.tabs.borrow().iter().any(|tab| closable(tab.url())) {
                            // Capital Z closes a page and marks it unread. With no page tab left to
                            // land on, show this window's console/index tab (opening one when absent).
                            show_console_tab(&strip);
                        }
                    }
                }
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let mut page_id = 0u64;
            if let Some(strip) = strip_of(browser) {
                let id = browser.identifier();
                let tabs = strip.tabs.borrow();
                if let Some(pane) = tabs.iter().map(|t| &t.pane).find(|p| p.has(id)) {
                    page_id = pane.page_id.get();
                }
            }
            report(browser, "/page_close", |body| {
                // A window/process going away is not the reader finishing the page: keep the read
                // mark (lowercase z/q and the index square report from do_close instead).
                body.insert("mark_read".into(), json!(false));
                if page_id != 0 {
                    body.insert("page_id".into(), json!(page_id));
                }
            });
            // A tab closed by `do_close` is already gone; a window closing reaches here with the
            // tab still in the strip and removes it here (a page can also go away by navigating to
            // a download, or by the window being destroyed, and the strip agrees either way).
            if let Some(strip) = strip_of(browser) {
                remove_tab(&strip, browser.identifier());
            }
        }
    }
}

/// The DNR spelling of a CEF resource type (`request.resource_type()`).
fn dnr_resource_type(kind: &ResourceType) -> &'static str {
    let raw = *kind.as_ref();
    if raw == *ResourceType::MAIN_FRAME.as_ref() {
        "main_frame"
    } else if raw == *ResourceType::SUB_FRAME.as_ref() {
        "sub_frame"
    } else if raw == *ResourceType::STYLESHEET.as_ref() {
        "stylesheet"
    } else if raw == *ResourceType::SCRIPT.as_ref() {
        "script"
    } else if raw == *ResourceType::IMAGE.as_ref() {
        "image"
    } else if raw == *ResourceType::FONT_RESOURCE.as_ref() {
        "font"
    } else if raw == *ResourceType::OBJECT.as_ref() {
        "object"
    } else if raw == *ResourceType::MEDIA.as_ref() {
        "media"
    } else if raw == *ResourceType::XHR.as_ref() {
        "xmlhttprequest"
    } else if raw == *ResourceType::PING.as_ref() {
        "ping"
    } else {
        "other"
    }
}

/// What the extension gate wants done with a navigation. Fails open: no gate installed means Allow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavVerdict {
    Allow,
    Deny { by: String },
    Redirect(String),
}

type NavGate = Arc<dyn Fn(&str, &str) -> NavVerdict + Send + Sync>;

/// Installed once before CEF boots (`skiffd browse`): asks the daemon's `/before_navigate` gate.
static NAVIGATE_GATE: OnceLock<NavGate> = OnceLock::new();

pub fn set_navigation_gate(gate: NavGate) {
    let _ = NAVIGATE_GATE.set(gate);
}

pub(crate) fn navigation_verdict(url: &str, ctx: &str) -> NavVerdict {
    match NAVIGATE_GATE.get() {
        Some(gate) => gate(url, ctx),
        None => NavVerdict::Allow,
    }
}

// Ad filtering: every browser this process owns gets a request handler; resource requests are
// checked against the compiled rule set before they leave the browser process (ADR-0004 Decision 3).
wrap_request_handler! {
    struct AdGuard;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut cef::Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut cef::Request>,
            _user_gesture: i32,
            is_redirect: i32,
        ) -> i32 {
            // Only top-level, non-redirect http(s) navigations are gated: subframes and redirects are
            // the page's own business, and internal schemes never reach an extension.
            if is_redirect != 0 {
                return 0;
            }
            let (Some(frame), Some(request)) = (frame, request) else {
                return 0;
            };
            if frame.is_main() == 0 {
                return 0;
            }
            let url = crate::ipc::userfree_to_string(&request.url());
            let current = crate::ipc::userfree_to_string(&frame.url());
            // One url is one row in this context: a navigation that names a page already live in
            // another tab goes to that tab instead of replacing this one or making another copy
            // (the old pinned-only rule, now every row whatever its pin). A closed row is not
            // redirected — the landing `/page_open` takes it over under its own id. Document urls
            // keep the reader's rule: the open lands a view row under the one root (ADR-0012).
            let external = url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("file://");
            // Returning to a page's OWN address (reload, a fragment jump, the markdown view toggling
            // back with `v`) stays in this tab: that is not navigating the page away, it is showing
            // its original again.
            let mut returns_to_own = false;
            if external
                && !crate::reader::is_document_url(&url)
                && !same_document(&current, &url)
                && let Some(browser) = browser.as_deref()
                && let Some((pid, live)) = row_for_url(&url)
                && live
            {
                let own = browser_page(browser).0;
                if pid == own && own != 0 {
                    returns_to_own = true;
                } else {
                    // The same tab showing an error page for this url must be allowed to retry it;
                    // focusing it would cancel `f` and keep the error page forever.
                    let same_error_tab = showing_error_page(browser)
                        && live_page(pid).is_some_and(|(_, _, live)| {
                            live.identifier() == browser.identifier()
                        });
                    if !same_error_tab {
                        if focus_live_page(pid) {
                            return 1;
                        }
                        if let Some(strip) = strip_of(browser) {
                            crate::trace(&format!("url identity: {url} -> page {pid}"));
                            strip.open_with_opener(&url, true, pid, "");
                            return 1;
                        }
                    }
                }
            }
            // A pinned page does not navigate away (the same rule the console follows): clicking a
            // link or a script navigating the main frame opens a new tab beside it and leaves the
            // pinned page on its own URL. Reloads and in-page jumps stay in place.
            if external
                && !returns_to_own
                && let Some(browser) = browser.as_deref()
                && cannot_navigate(browser)
                && !same_document(&current, &url)
                && let Some(strip) = strip_of(browser) {
                    crate::trace(&format!("pinned: {url} -> new tab"));
                    let opener = opener_of(browser);
                    strip.open_with_opener(&url, true, 0, &opener);
                    return 1;
                }
            // A document navigation goes to the reader view while the page row keeps the document
            // address (the load-start handler reports it).
            if crate::reader::is_document_url(&url) {
                let view = crate::reader::capture_url(&url);
                request.set_url(Some(&CefString::from(view.as_str())));
                return 0;
            }
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return 0;
            }
            match crate::app::navigation_verdict(&url, "") {
                NavVerdict::Allow => 0,
                NavVerdict::Deny { by } => {
                    crate::trace(&format!("navigate: denied {url} (by {by})"));
                    1
                }
                NavVerdict::Redirect(to) => {
                    crate::trace(&format!("navigate: {url} -> {to}"));
                    request.set_url(Some(&CefString::from(to.as_str())));
                    0
                }
            }
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut cef::Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut cef::Request>,
            _is_navigation: i32,
            _is_download: i32,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(AdResource::new())
        }
    }
}

wrap_resource_request_handler! {
    struct AdResource;

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut cef::Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut cef::Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let url = crate::ipc::userfree_to_string(&request.url());
            let kind = dnr_resource_type(&request.resource_type());
            if adblock_blocks(&url, kind) {
                crate::trace(&format!("adblock: cancelled {url} ({kind})"));
                ReturnValue::CANCEL
            } else {
                ReturnValue::CONTINUE
            }
        }
    }
}

/// The request handler every skiff browser gets: windows, embedded captures and batch exports alike,
/// so a rule blocks the same request whichever browser the process owns.
pub(crate) fn request_handler() -> RequestHandler {
    AdGuard::new()
}

wrap_client! {
    struct SkiffClient {
        window: WindowSlot,
        // Handed to this client's `Life`: the strip holding the browser needs its id from the moment the
        // browser exists, not from the moment something asks.
        id: PaneId,
        instance: Rc<Cell<u32>>,
    }

    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(crate::app::request_handler())
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(Keys::new())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Chrome::new(self.window.clone(), self.instance.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Page::new())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.id.clone()))
        }
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            crate::ipc::received_async(frame, message)
        }
    }
}

wrap_browser_view_delegate! {
    struct SkiffBrowserView {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        // A window may hold only one *Chrome style* browser view (CEF says so out loud when you try),
        // and a strip is many views by definition. Alloy is the runtime style that allows it — CEF
        // defaults to Chrome style "unless Alloy is specifically requested" (browser_view_impl.cc).
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::from(cef::sys::cef_runtime_style_t::CEF_RUNTIME_STYLE_ALLOY)
        }
    }
}

wrap_window_delegate! {
    struct SkiffWindow {
        strip: Rc<Strip>,
        registered: Cell<bool>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1280, height: 900 }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        // The window and the views inside it must agree: Alloy window, Alloy browser views, many views.
        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::from(cef::sys::cef_runtime_style_t::CEF_RUNTIME_STYLE_ALLOY)
        }

        // Frameless. The compositor still gets a real window to tile.
        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        // These have to be said out loud: this binding's defaults are 0 for every `can_*`, while CEF's
        // own default is true. A window that says it cannot be resized advertises min == max in
        // WM_NORMAL_HINTS, and a tiling compositor floats exactly those (niri did) — the window was
        // never a dialog, it just refused to be resized.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn on_window_created(&self, window: Option<&mut Window>) {
            crate::trace("window created");
            // A name from the first frame: the window exists before any page has a title.
            if let Some(window) = window.as_ref() {
                let line = CefString::from(window_title("", self.strip.instance.get()).as_str());
                window.set_title(Some(&line));
            }
            if let Some(window) = window.as_ref() {
                *self.strip.window.borrow_mut() = Some(retain(window));
            }
            let Some(window) = window else { return };
            // The same argument as the browser surface: the window is paper until the page paints.
            window.set_background_color(0xFFFF_FFFF);
            // Every tab is a child of the window. The rail is not a child at all: it is drawn by the
            // visible page (`rail.js`), because CEF Views has no paint hook and a page is the only
            // surface skiff owns.
            for tab in self.strip.tabs.borrow().iter() {
                let mut child = View::from(&tab.pane.view);
                child.set_visible(0);
                window.add_child_view(Some(&mut child));
            }
            window.show();
            self.strip.show(self.strip.active.get());
            // A window is created in front: CEF's activation callback confirms it, and this keeps
            // the load that is about to land from being refused the active mark before that callback.
            self.strip.focused.set(true);
            if !self.registered.replace(true) {
                LIVE.fetch_add(1, Ordering::SeqCst);
            }
            // The window exists, so it can be raised: this is the moment the daemon may be told about it.
            self.strip.register();
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: i32) {
            self.strip.focused.set(active != 0);
            if active != 0 {
                self.strip.report_active();
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            // Before the strip forgets itself: a registration that outlived its window would route
            // clicks at a window that is not there.
            self.strip.unregister();
            *self.strip.window.borrow_mut() = None;
            let strip = self.strip.clone();
            let was_main = strip.instance.get() == 0;
            STRIPS.with(|strips| strips.borrow_mut().retain(|s| !Rc::ptr_eq(s, &strip)));
            // Main is a role, not a fixed window: when it closes, the lowest-numbered sidecar takes
            // over (no other window is renumbered).
            if was_main {
                let heir = STRIPS.with(|strips| {
                    strips
                        .borrow()
                        .iter()
                        .filter(|s| s.instance.get() > 0)
                        .min_by_key(|s| s.instance.get())
                        .cloned()
                });
                if let Some(heir) = heir {
                    heir.promote_to_main();
                    rehome_hold(&strip, &heir);
                }
            }
            if LIVE.fetch_sub(1, Ordering::SeqCst) == 1 {
                quit_message_loop();
            }
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            // The window closes; the browsers inside it close with the views they live in.
            1
        }
    }
}

// Skiff's `App`: the one object CEF asks, before `initialize`, which schemes it may serve — and, after
// `initialize`, when the browser process exists and a window may be built.
wrap_app! {
    struct SkiffApp;

    impl App {
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            let Some(registrar) = registrar else { return };
            // STANDARD gives the panel a real origin (so wasm, cookies and storage behave); SECURE keeps
            // it a secure context; FETCH_ENABLED lets the page fetch its own assets with CORS rules
            // instead of the opaque scheme default. LOCAL is deliberately absent: a local scheme
            // document gets an opaque origin, and the reader's EPUB chapters are same-origin iframes
            // whose parent must measure and drive them (ADR-0012).
            let options = SchemeOptions::STANDARD.get_raw()
                | SchemeOptions::SECURE.get_raw()
                // Module scripts and `fetch` are CORS requests; without this the panel's own script
                // never reaches the factory (the document and its stylesheet do).
                | SchemeOptions::CORS_ENABLED.get_raw()
                | SchemeOptions::FETCH_ENABLED.get_raw();
            let scheme = CefString::from(panel::SCHEME);
            registrar.add_custom_scheme(Some(&scheme), options as i32);
        }

        // Every other browser on this desktop lays pages out at the display's own scale factor; mudra's
        // chromium pins 1.0, and the user asked for that look. Pinned here, once, for the browser process
        // only -- CEF hands the effective factor to each renderer itself, so repeating it there would be a
        // second statement of the same fact.
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(line) = command_line else { return };
            // CEF passes an empty process_type for the browser process and a name for every child; None
            // means the same as empty here, so both count as "us".
            let browser = process_type.map(|kind| kind.to_string().is_empty()).unwrap_or(true);
            if !browser {
                return;
            }
            let name = CefString::from(SWITCH_SCALE);
            let value = CefString::from(SCALE_LOCKED);
            line.append_switch_with_value(Some(&name), Some(&value));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(Ready::new())
        }

        // The renderer half of the console channel: this App is what every renderer subprocess runs,
        // and its handler is where `__skiff_invoke` becomes a V8 function.
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(crate::ipc::render_handler())
        }
    }
}

wrap_browser_process_handler! {
    struct Ready;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            // Apply the proxy preference before any browser exists so the first navigation uses it
            // (the preference write works now that the error string is a writable CefString).
            crate::apply_proxy_settings();
            // The scheme handler comes after registration and after the context exists; the browser can
            // only load `skiff://` once this has run.
            let mut factory = panel::factory();
            let scheme = CefString::from(panel::SCHEME);
            register_scheme_handler_factory(Some(&scheme), None, Some(&mut factory));

            // A collect job or a batch takes the context instead of a window: one process, one mode.
            crate::trace("context initialized (first moment a window can be built)");
            if crate::collect::start() {
                return;
            }
            if crate::batch::start() {
                return;
            }
            // A browser process is told where its control socket goes before `initialize`: from here on,
            // windows arrive as requests (`/window_open`) instead of as argv. This is the moment the
            // listener may start, because this is the first moment a request can make a browser.
            if crate::host::start() {
                return;
            }
            // Nobody asked for windows to be made on request — the `cef` probe, which is here to show
            // that the renderer boots. One blank window is the visible form of that.
            let _ = open_window("about:blank");
        }
    }
}

/// The App object handed to `execute_process` and `initialize`.
pub fn app() -> App {
    SkiffApp::new()
}

/// One window showing `target`: sidecar when a window exists, main when this is the first. Called on
/// CEF's UI thread, which is where a browser may be created.
///
/// Returns whether CEF made the window. `window_create_top_level` runs the delegate's
/// `on_window_created` before it returns, so the strip's own window slot answers the question: `false`
/// means there is nothing on screen, which the caller that promised a window must report instead of
/// returning as if it had opened one.
pub fn open_window(target: &str) -> bool {
    let target = resolve_url_if_local(target);
    if let Some(pid) = page_for_url(&target) {
        if focus_live_page(pid) {
            return true;
        }
        return open_window_for(&target, Some(pid));
    }
    open_window_for(&target, None)
}

/// One window holding `targets` as tabs, in order; the first is the one on screen.
///
/// A strip is filled *before* it is handed to `window_create_top_level`: the delegate's
/// `on_window_created` adds every view it finds, so a window is never shown with fewer tabs than it
/// was asked for, and a restored session arrives as its windows rather than as a flicker of one-tab
/// windows.
///
/// `instance` is the requested number (`0` main, `N` sidecar N), or `None` to allocate: main when no
/// window exists, else the smallest free sidecar number. Main always carries a console tab; a sidecar
/// starts with exactly the tabs it was asked for.
fn open_window_with(
    targets: &[(String, Option<u64>)],
    with_console: bool,
    instance: Option<u32>,
    opener: &str,
) -> bool {
    let instance = match instance {
        Some(n) => n,
        None if main_strip().is_none() => 0,
        None => next_sidecar_instance(),
    };
    let with_console = with_console || instance == 0;
    let hold = NEXT_HOLD.with(|slot| {
        let id = slot.get();
        slot.set(id + 1);
        id
    });
    let strip = Rc::new(Strip {
        window: Rc::new(RefCell::new(None)),
        tabs: RefCell::new(Vec::new()),
        active: Cell::new(0),
        focused: Cell::new(false),
        registration: RefCell::new(None),
        instance: Rc::new(Cell::new(instance)),
        active_page: Cell::new(0),
        hold,
    });
    STRIPS.with(|strips| strips.borrow_mut().push(strip.clone()));
    if with_console {
        strip.open(CONSOLE, targets.is_empty(), 0);
    }
    for (index, (url, page_id)) in targets.iter().enumerate() {
        // A restored tab or a reopened row names the row it was opened for, so the pane carries the
        // id from its first load; the store revives that row instead of archiving the same url again.
        strip.open_with_opener(url, index == 0, page_id.unwrap_or(0), opener);
    }
    if targets.is_empty() && !with_console {
        strip.open(CONSOLE, true, 0);
    }
    let mut window_delegate = SkiffWindow::new(Rc::clone(&strip), Cell::new(false));
    window_create_top_level(Some(&mut window_delegate));
    let made = strip.window.borrow().is_some();
    if !made {
        // A strip nobody holds is a strip no keypress may find: forget it, so the next request starts
        // from the same state a fresh process would.
        STRIPS.with(|strips| strips.borrow_mut().retain(|s| !Rc::ptr_eq(s, &strip)));
    } else {
        strip.publish();
    }
    made
}

// ================= the last session =================

/// One page this process is showing, as the daemon knows it: the row, the address, the title.
///
/// The row id is what makes a restore revive the row instead of archiving the same url twice; the url and
/// title are what the answer needs when that row is closed (a closed row still carries both, but the
/// hold must not depend on it).
#[derive(Clone)]
struct HeldTab {
    page: u64,
    url: String,
    title: String,
}

/// One window instance's session record: its instance number, whether it holds a console tab, and
/// its pages in the order they were made. A closed window's record stays (its pages were open when the
/// reader left them); `hold` is the live strip's slot id and never reused.
#[derive(Clone)]
struct HeldWindow {
    hold: u64,
    instance: u32,
    console: bool,
    tabs: Vec<HeldTab>,
}

thread_local! {
    /// The windows and pages this session holds, per window.
    ///
    /// Not the store's open rows: a row stops being open when its tab does, and closing a window closes
    /// every row it held, so `/session` answered `{}` after every clean quit and the next start always
    /// fell back to the index. The set of pages that were open is a fact about the **session**, not
    /// about a row's lifetime, so the process keeps it and the daemon — the store's only writer —
    /// writes down what it is told, in one state slot. Multi-window: one record per window instance.
    static HELD: RefCell<Vec<HeldWindow>> = const { RefCell::new(Vec::new()) };
}

fn strip_has_console(strip: &Strip) -> bool {
    strip
        .tabs
        .borrow()
        .iter()
        .any(|tab| tab.url().starts_with(CONSOLE))
}

/// A tab was opened for row `page` in `strip`: it is part of this session until the reader closes it.
///
/// `skiff://` and a load with no row (`about:blank`, an error page) never enter: the first is chrome, the
/// second names nothing the store could bring back.
fn hold_page(strip: &Strip, page: u64, url: &str, title: &str) {
    if page == 0
        || !(url.starts_with("http://")
            || url.starts_with("https://")
            || url.starts_with("file://"))
    {
        return;
    }
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        // A page lives in exactly one window: moving it between instances moves its hold entry too.
        for entry in held.iter_mut() {
            entry.tabs.retain(|tab| tab.page != page);
        }
        let console = strip_has_console(strip);
        let instance = strip.instance.get();
        let hold = strip.hold;
        if let Some(entry) = held.iter_mut().find(|entry| entry.hold == hold) {
            entry.instance = instance;
            entry.console = console;
            entry.tabs.push(HeldTab {
                page,
                url: url.to_string(),
                title: title.to_string(),
            });
        } else {
            held.push(HeldWindow {
                hold,
                instance,
                console,
                tabs: vec![HeldTab {
                    page,
                    url: url.to_string(),
                    title: title.to_string(),
                }],
            });
        }
    });
    publish_held();
}

/// The reader closed that page's tab: the session no longer holds it, so the next start must not bring it
/// back.
///
/// A page that goes down with its window does **not** come through here — no `z` was pressed for those,
/// they were open when the session ended, and they are the case the hold exists for.
fn forget_held(page: u64) {
    if page == 0 {
        return;
    }
    let gone = HELD.with(|held| {
        let mut held = held.borrow_mut();
        let before: usize = held.iter().map(|w| w.tabs.len()).sum();
        for entry in held.iter_mut() {
            entry.tabs.retain(|tab| tab.page != page);
        }
        held.retain(|entry| !entry.tabs.is_empty());
        let after: usize = held.iter().map(|w| w.tabs.len()).sum();
        before != after
    });
    if gone {
        publish_held();
    }
}

/// Tell the daemon what this process holds. Nothing here touches the store: the daemon is the writer, and
/// it already has a socket open to every window (ADR-0002).
///
/// One instance number may appear once: a duplicate (a closed main's record beside a promoted sidecar)
/// gets the smallest free sidecar number, and the window that is currently main keeps 0.
fn publish_held() {
    let live: Vec<u64> =
        STRIPS.with(|strips| strips.borrow().iter().map(|strip| strip.hold).collect());
    let windows: Vec<Value> = HELD.with(|held| {
        let mut held = held.borrow_mut();
        // Live windows keep their instance numbers first; a closed window's record only takes a
        // free one when it collides (the live strip is the truth for a number that is on screen).
        let mut order: Vec<usize> = (0..held.len()).collect();
        order.sort_by_key(|&i| u8::from(!live.contains(&held[i].hold)));
        let mut taken: Vec<u32> = Vec::new();
        let mut main_taken = false;
        let mut assigned = vec![0u32; held.len()];
        for &i in &order {
            let cur = held[i].instance;
            let inst = if cur == 0 {
                if main_taken {
                    free_hold_instance(&held, &taken)
                } else {
                    main_taken = true;
                    0
                }
            } else if taken.contains(&cur) {
                free_hold_instance(&held, &taken)
            } else {
                cur
            };
            assigned[i] = inst;
            if inst != 0 {
                taken.push(inst);
            }
        }
        let mut kept: Vec<HeldWindow> = Vec::with_capacity(held.len());
        for (i, mut w) in held.drain(..).enumerate() {
            if w.tabs.is_empty() {
                continue;
            }
            w.instance = assigned[i];
            kept.push(w);
        }
        kept.iter()
            .map(|w| {
                json!({
                    "instance": w.instance,
                    "console": w.console,
                    "tabs": w.tabs.iter().map(|t| json!({
                        "id": t.page,
                        "url": t.url,
                        "title": t.title,
                    })).collect::<Vec<Value>>(),
                })
            })
            .collect()
    });
    let request = json!({ "verb": "/session_hold", "windows": windows }).to_string();
    let answer = crate::ipc::daemon(&request);
    crate::trace(&format!(
        "the session holds {} window(s) → {answer}",
        windows.len()
    ));
}

fn free_hold_instance(held: &[HeldWindow], taken: &[u32]) -> u32 {
    let mut n = 1u32;
    loop {
        if !taken.contains(&n) && !held.iter().any(|w| w.instance == n) {
            return n;
        }
        n += 1;
    }
}

/// Main closed while sidecars live: the lowest-numbered sidecar becomes main (number 0), and the closed
/// main's session record — if it still holds pages — gets a free sidecar number so nothing is lost.
fn rehome_hold(old_main: &Strip, heir: &Strip) {
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        let old_idx = held.iter().position(|w| w.hold == old_main.hold);
        let heir_idx = held.iter().position(|w| w.hold == heir.hold);
        match (old_idx, heir_idx) {
            (Some(oi), Some(hi)) => {
                held[hi].instance = 0;
                if held[oi].tabs.is_empty() {
                    held.remove(oi);
                } else {
                    let mut n = 1u32;
                    while held.iter().any(|w| w.instance == n) {
                        n += 1;
                    }
                    held[oi].instance = n;
                }
            }
            (None, Some(hi)) => held[hi].instance = 0,
            _ => {}
        }
    });
    publish_held();
}

impl Strip {
    /// This sidecar becomes main: its instance number is 0 and its window title drops the sidecar tag.
    fn promote_to_main(&self) {
        if self.instance.get() == 0 {
            return;
        }
        self.instance.set(0);
        let title = {
            let tabs = self.tabs.borrow();
            let page = tabs
                .get(self.active.get())
                .map(|tab| tab.pane.title.borrow().clone())
                .unwrap_or_default();
            window_title(&page, 0)
        };
        if let Some(window) = self.window.borrow().as_ref() {
            window.set_title(Some(&CefString::from(title.as_str())));
        }
        crate::trace(&format!("window hold {} promoted to main", self.hold));
        self.publish();
    }
}

/// One window the last session left open: its instance number, whether it holds a console tab, and
/// its tabs as `(url, row id)`.
struct RestoredWindow {
    instance: u32,
    console: bool,
    tabs: Vec<(String, Option<u64>)>,
}

/// A restorable tab row from `/session`: the console and the rail are skiff itself, not pages a
/// reader went to, so they never become restore targets. Local documents (`file://`) are pages too.
fn tab_target(row: &Value) -> Option<(String, Option<u64>)> {
    let url = row.get("url")?.as_str()?.trim();
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
        return None;
    }
    Some((url.to_string(), row.get("id").and_then(Value::as_u64)))
}

/// The windows and pages the last session left open, as the daemon knows them.
///
/// The store is the daemon's (ADR-0002), so this asks rather than reads: the answer is the store's open
/// rows merged with the windows the last browser process held (the daemon keeps both, so a clean quit —
/// which closes every row — still restores what was on screen). Nothing is remembered here — a browser
/// process that restored from its own list would be a second copy of the store, and the copy is the thing
/// that goes stale.
fn remembered() -> Vec<RestoredWindow> {
    let answer = crate::ipc::daemon(r#"{"verb":"/session"}"#);
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return Vec::new();
    };
    let mut out: Vec<RestoredWindow> = Vec::new();
    if let Some(windows) = value.get("windows").and_then(Value::as_array) {
        for w in windows {
            let instance = w.get("instance").and_then(Value::as_u64).unwrap_or(0) as u32;
            let console = w.get("console").and_then(Value::as_bool).unwrap_or(false);
            let tabs: Vec<(String, Option<u64>)> = w
                .get("tabs")
                .and_then(Value::as_array)
                .map(|rows| rows.iter().filter_map(tab_target).collect())
                .unwrap_or_default();
            if !tabs.is_empty() || instance == 0 {
                out.push(RestoredWindow {
                    instance,
                    console,
                    tabs,
                });
            }
        }
    }
    if out.is_empty() {
        // Fallback: a flat page list (no per-window record) becomes one main window.
        let tabs: Vec<(String, Option<u64>)> = value
            .get("pages")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(tab_target).collect())
            .unwrap_or_default();
        if !tabs.is_empty() {
            out.push(RestoredWindow {
                instance: 0,
                console: true,
                tabs,
            });
        }
    }
    // Main first, then sidecars by number.
    out.sort_by_key(|w| {
        if w.instance == 0 {
            (0u8, 0u32)
        } else {
            (1u8, w.instance)
        }
    });
    out
}

/// A browser process's first windows when nobody named a page: the last session's window instances,
/// or one main window on the index.
fn restore() -> (bool, usize) {
    let windows = remembered();
    if windows.is_empty() {
        let made = open_window_with(&[], true, Some(0), "");
        crate::trace(&format!("restored nothing: index opened ({made})"));
        return (made, 0);
    }
    let mut made_any = false;
    let mut pages = 0usize;
    if !windows.iter().any(|w| w.instance == 0) {
        // A restored session always has a main window to open unheld rows in.
        made_any |= open_window_with(&[], true, Some(0), "");
    }
    for w in &windows {
        let made = open_window_with(&w.tabs, w.console || w.instance == 0, Some(w.instance), "");
        made_any |= made;
        pages += w.tabs.len();
    }
    crate::trace(&format!(
        "restored {} page(s) in {} window(s) from the last session ({made_any})",
        pages,
        windows.len()
    ));
    (made_any, pages)
}

// A restore asked for over the control socket: `/window_open` with no address.
//
// The daemon round trip has to happen on the UI thread, because that is the thread the verb dispatcher
// was installed on (`ipc::set_invoke` is thread-local) — and it is the same thread a browser may be made
// on, which is why the whole of it is one task and not two.
wrap_task! {
    struct Restore {
        reply: std::sync::mpsc::Sender<Value>,
    }

    impl Task {
        fn execute(&self) {
            let (made, pages) = restore();
            let answer = if made {
                json!({ "ok": true, "restored": pages, "windows": live_windows() })
            } else {
                json!({ "ok": false, "err": "CEF made no window for the last session" })
            };
            if self.reply.send(answer).is_err() {
                crate::trace("no one is waiting for this restored window any more");
            }
        }
    }
}

/// Restore the last session, from any thread: post to the UI thread and wait for its answer.
pub fn restore_on_ui() -> Value {
    let (reply, answer) = std::sync::mpsc::channel();
    let mut task = Restore::new(reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    match answer.recv_timeout(OPEN_TIMEOUT) {
        Ok(answer) => answer,
        Err(_) => json!({
            "ok": false,
            "err": format!("the browser process did not restore a window within {OPEN_TIMEOUT:?}"),
        }),
    }
}

// ================= what the windows are showing =================

/// Every window's tabs, in strip order, with the one that is on screen.
///
/// `live_windows()` is a count, and a count cannot answer "did the restore bring both pages back" or
/// "did `z` close a tab or a window". This is that answer, from outside the process: the strip is the
/// only thing that knows it, and it lives on the UI thread.
fn tab_report() -> Value {
    STRIPS.with(|strips| {
        let windows: Vec<Value> = strips
            .borrow()
            .iter()
            .map(|strip| {
                let tabs = strip.tabs.borrow();
                json!({
                    "tabs": tabs.len(),
                    "active": strip.active.get(),
                    "pages": tabs
                        .iter()
                        .map(|tab| json!({ "url": tab.url(), "title": tab.pane().title.borrow().clone() }))
                        .collect::<Vec<Value>>(),
                })
            })
            .collect();
        json!({ "windows": windows })
    })
}

// A report asked for over the control socket: `/host_tabs`, which is a question only the UI thread can
// answer (the strips are thread-local), so it travels the same way a window request does.
wrap_task! {
    struct Report {
        reply: std::sync::mpsc::Sender<Value>,
    }

    impl Task {
        fn execute(&self) {
            let answer = tab_report();
            if self.reply.send(answer).is_err() {
                crate::trace("no one is waiting for this report any more");
            }
        }
    }
}

/// What this process is showing, from any thread: the window count and each window's tabs.
pub fn tabs_on_ui() -> Value {
    let (reply, answer) = std::sync::mpsc::channel();
    let mut task = Report::new(reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    match answer.recv_timeout(OPEN_TIMEOUT) {
        Ok(answer) => answer,
        Err(_) => json!({
            "ok": false,
            "err": format!("the browser process did not report its tabs within {OPEN_TIMEOUT:?}"),
        }),
    }
}

// ================= the active page and the rail's verbs =================

/// Tab positions of one strip ordered by viewing recency: pages in `recent` first (in its order),
/// then pages never seen this run, then `0` entries (the console, or a tab whose row id has not
/// landed yet). Ties keep strip order. The tab list is `ids`, one `page_id` per tab.
pub fn mru_order(ids: &[u64], recent: &[u64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..ids.len()).collect();
    let rank = |id: u64| -> (u8, usize) {
        if id == 0 {
            return (2, 0);
        }
        match recent.iter().position(|&r| r == id) {
            Some(at) => (0, at),
            None => (1, 0),
        }
    };
    order.sort_by_key(|&i| (rank(ids[i]), i));
    order
}

/// Drop a page from the recency list (it closed; a closed row's id is never shown again).
fn forget_recent(id: u64) {
    if id != 0 {
        RECENT.with(|recent| recent.borrow_mut().retain(|&r| r != id));
    }
}

/// Run one snippet of JavaScript in every console tab this process holds.
///
/// Every console page is a tab here, in this process's own strips — one browser process owns every
/// window — so a push is one call per console tab and needs no channel of its own.
fn with_console_all(code: &str) {
    let code = CefString::from(code);
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            for tab in strip.tabs.borrow().iter() {
                if !tab.url().starts_with(CONSOLE) {
                    continue;
                }
                if let Some(frame) = tab.browser().and_then(|b| b.main_frame()) {
                    frame.execute_java_script(Some(&code), None, 0);
                }
            }
        }
    });
}

/// Run one snippet in the console tab of **one** strip: a window's active page is its own, so a
/// console in main must not be told what sidecar 1 is showing.
fn with_console_of(strip: &Strip, code: &str) {
    let code = CefString::from(code);
    let frames: Vec<_> = strip
        .tabs
        .borrow()
        .iter()
        .filter(|tab| tab.url().starts_with(CONSOLE))
        .filter_map(|tab| tab.browser())
        .filter_map(|browser| browser.main_frame())
        .collect();
    for frame in frames {
        frame.execute_java_script(Some(&code), None, 0);
    }
}

/// Run a snippet in every page of this process (every window, every tab).
fn all_frames(code: &str) {
    let code = CefString::from(code);
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            for tab in strip.tabs.borrow().iter() {
                if let Some(frame) = tab.browser().and_then(|b| b.main_frame()) {
                    frame.execute_java_script(Some(&code), None, 0);
                }
            }
        }
    });
}

/// Refresh the chrome of every window: each strip pushes its own single rail snapshot and pokes the
/// rest of the page chrome. Used for config-wide changes, which are not owned by one strip.
fn notify_all() {
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            strip.notify();
        }
    });
}

/// A delta frame from the daemon: hand the rows that moved to every page.
///
/// The console applies them by id (`on_delta`), and an ordinary page's status bar only picks the
/// row matching its own `page_id`. A write anywhere — this window's own report, the console, a CLI
/// call — reaches each surface as the rows it changed, not as a second full scan.
pub fn delta(delta: Value) {
    let payload = delta.to_string();
    let quoted = serde_json::to_string(&payload).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "window.__skiff_delta && window.__skiff_delta(JSON.parse({quoted})); \
         window.__skiff_page_delta && window.__skiff_page_delta(JSON.parse({quoted}))"
    );
    all_frames(&script);
}

/// A window-inventory frame from the daemon: every console page learns which window instance holds
/// which page (the square / numbered four-corners markers and the sidecar map).
pub fn windows_changed(windows: Value) {
    let payload = json!({ "windows": windows }).to_string();
    let quoted = serde_json::to_string(&payload).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!("window.__skiff_windows && window.__skiff_windows(JSON.parse({quoted}))");
    with_console_all(&script);
}

/// Show one transient message in every page's bottom-bar message slot (background capture events,
/// daemon notices). The page-side bar owns the timeout and the message-over-hover priority.
pub fn flash(text: &str) {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    let code = format!("window.__skiff_message && window.__skiff_message({quoted})");
    all_frames(&code);
}

/// A config frame from the daemon: every console page applies the new values, and every page's
/// chrome re-reads the numbers it draws (rail, scrollbar, hints, omnibar, keymap).
pub fn config_changed(config: Value) {
    set_keybindings(&config);
    let proxy = config
        .get("browserProxy")
        .and_then(Value::as_str)
        .map(str::trim);
    let rules: Vec<(String, String)> = config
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
        .unwrap_or_default();
    crate::set_proxy_config(proxy, rules);
    let payload = config.to_string();
    let quoted = serde_json::to_string(&payload).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "window.__skiff_config && window.__skiff_config(JSON.parse({quoted}))"
    );
    all_frames(&script);
    // The rail geometry was cached by `set_keybindings` above; every strip pushes the new snapshot
    // along with the rest of the chrome poke, so no page has to pull `/rail_state`.
    notify_all();
}

/// `/page_self`: the row id of the pane this browser is showing (`0` for a page without a row, such
/// as the console). The page-side status bar asks this instead of guessing from the URL.
pub fn page_self(browser: Option<&Browser>) -> String {
    let Some(browser) = browser else {
        return r#"{"ok":false,"err":"no browser"}"#.to_string();
    };
    let id = browser.identifier();
    let page_id = strip_of(browser)
        .and_then(|strip| {
            let tabs = strip.tabs.borrow();
            tabs.iter()
                .map(|tab| &tab.pane)
                .find(|pane| pane.has(id))
                .map(|pane| pane.page_id.get())
        })
        .unwrap_or(0);
    json!({ "ok": true, "page_id": page_id }).to_string()
}

/// `/active_page`: the page active in the asking window (`0` = none yet). A console page reads its
/// own window's active page; a caller with no window gets the focused one's.
pub fn active_page(browser: Option<&Browser>) -> String {
    let id = browser
        .and_then(strip_of)
        .map(|strip| strip.active_page.get())
        .unwrap_or_else(|| {
            STRIPS.with(|strips| {
                let strips = strips.borrow();
                let strip = strips
                    .iter()
                    .find(|strip| strip.focused.get())
                    .or_else(|| strips.first());
                strip.map(|strip| strip.active_page.get()).unwrap_or(0)
            })
        });
    json!({ "ok": true, "page_id": id }).to_string()
}

/// `/active_pages`: every open page in every window, most recently viewed first (MRU), with the
/// window instance it lives in (`instance`: 0 = main, N = sidecar N). Pages never viewed this run
/// follow in strip order. The omnibar's `p` list shows this order and draws the main square or the
/// numbered sidecar corners from `instance` — the same marker the index row carries.
pub fn active_pages() -> String {
    let found: Vec<(u64, Value)> = STRIPS.with(|strips| {
        let mut out = Vec::new();
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            let instance = strip.instance.get();
            let active_tab = strip.active.get();
            for (ti, tab) in tabs.iter().enumerate() {
                let id = tab.pane.page_id.get();
                if id == 0 {
                    continue;
                }
                out.push((
                    id,
                    json!({
                        "page_id": id,
                        "title": tab.pane.title.borrow().clone(),
                        "url": tab.pane.url.clone(),
                        "instance": instance,
                        "active": ti == active_tab,
                    }),
                ));
            }
        }
        out
    });
    let ids: Vec<u64> = found.iter().map(|(id, _)| *id).collect();
    let order = RECENT.with(|recent| mru_order(&ids, &recent.borrow()));
    let pages: Vec<Value> = order.into_iter().map(|i| found[i].1.clone()).collect();
    json!({ "ok": true, "pages": pages }).to_string()
}

/// How long `/exec_js` waits for a page's answer. The page wrapper's promise can be asynchronous, but
/// an evaluation that never settles must not hold an outside caller's HTTP/socket request forever.
const EXEC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The request id in the page wrapper and the sender waiting for its `/exec_js_result` reply.
static EXEC_SEQ: AtomicU64 = AtomicU64::new(1);
static EXEC_PENDING: OnceLock<
    Mutex<std::collections::HashMap<u64, std::sync::mpsc::Sender<Value>>>,
> = OnceLock::new();

fn exec_pending() -> &'static Mutex<std::collections::HashMap<u64, std::sync::mpsc::Sender<Value>>>
{
    EXEC_PENDING.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The frame of a browser by its CEF id, or `None` when that pane has gone away. Called on CEF's
/// UI thread from a posted task.
fn browser_frame(browser_id: i32) -> Option<Frame> {
    if browser_id == 0 {
        return None;
    }
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            for tab in tabs.iter() {
                if tab.pane.has(browser_id)
                    && let Some(frame) = tab.pane.browser().and_then(|b| b.main_frame())
                {
                    return Some(frame);
                }
            }
        }
        None
    })
}

wrap_task! {
    struct ResolveCall {
        browser_id: i32,
        id: i32,
        reply: String,
    }

    impl Task {
        fn execute(&self) {
            let Some(frame) = browser_frame(self.browser_id) else {
                return;
            };
            let script = format!(
                "window.__skiff_resolve && window.__skiff_resolve({}, JSON.parse({}))",
                self.id,
                crate::ipc::js_literal(&self.reply)
            );
            frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
        }
    }
}

/// Resolve a page's pending `__skiff_invoke` promise from any thread: the script runs as a UI task.
pub fn post_resolve_call(browser_id: i32, id: i32, reply: String) {
    let mut task = ResolveCall::new(browser_id, id, reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
}

/// The page `/exec_js` should run in: an explicit `page_id`, else the active page, else the visible
/// pane (usually the console). Called on CEF's UI thread.
fn exec_frame(page_id: Option<u64>) -> Option<Frame> {
    let explicit = page_id;
    let wanted = explicit.or_else(|| {
        // Default target: the active page of the focused window (or any window if none is focused).
        STRIPS.with(|strips| {
            let strips = strips.borrow();
            let strip = strips
                .iter()
                .find(|strip| strip.focused.get())
                .or_else(|| strips.first());
            let id = strip.map(|strip| strip.active_page.get()).unwrap_or(0);
            (id != 0).then_some(id)
        })
    });
    STRIPS.with(|strips| {
        let strips = strips.borrow();
        if let Some(id) = wanted {
            for strip in strips.iter() {
                let tabs = strip.tabs.borrow();
                for tab in tabs.iter() {
                    if tab.pane.page_id.get() == id
                        && let Some(frame) = tab.pane.browser().and_then(|b| b.main_frame())
                    {
                        return Some(frame);
                    }
                }
            }
            if explicit.is_some() {
                return None;
            }
        }
        for strip in strips.iter() {
            let tabs = strip.tabs.borrow();
            if let Some(tab) = tabs.get(strip.active.get())
                && let Some(frame) = tab.pane().browser().and_then(|b| b.main_frame())
            {
                return Some(frame);
            }
        }
        None
    })
}

/// The wrapper injected into the page: evaluate the code, await a returned promise, serialise the
/// value to JSON and send it back through the page's own `__skiff_invoke` channel. A thrown error
/// or a rejected promise becomes `{"ok":false,"error":…}`; a value JSON cannot represent falls
/// back to `String(value)` instead of silently dropping the answer.
pub fn exec_js_script(id: u64, code: &str) -> String {
    let quoted = serde_json::to_string(code).unwrap_or_else(|_| "\"\"".to_string());
    let mut script = String::with_capacity(code.len() + 640);
    script.push_str("(function () {\n");
    script.push_str(&format!("  var __id = {id};\n"));
    script.push_str("  var __done = function (payload) {\n");
    script.push_str("    try {\n");
    script.push_str("      payload.verb = \"/exec_js_result\";\n");
    script.push_str("      payload.id = __id;\n");
    script.push_str("      if (typeof window.__skiff_invoke === \"function\") window.__skiff_invoke(0, JSON.stringify(payload));\n");
    script.push_str("    } catch (e) {}\n");
    script.push_str("  };\n");
    script.push_str("  var __value;\n");
    script.push_str("  try { __value = (0, eval)(");
    script.push_str(&quoted);
    script.push_str(
        "); } catch (e) { __done({ ok: false, error: String((e && e.stack) || e) }); return; }\n",
    );
    script.push_str("  Promise.resolve(__value).then(function (value) {\n");
    script.push_str("    var kind = \"json\", json;\n");
    script.push_str("    try {\n");
    script.push_str("      json = JSON.stringify(value);\n");
    script.push_str("      if (json === undefined) { kind = \"undefined\"; json = null; }\n");
    script.push_str("    } catch (e) {\n");
    script.push_str("      kind = \"string\";\n");
    script.push_str(
        "      try { json = String(value); } catch (e2) { json = \"[unserializable]\"; }\n",
    );
    script.push_str("    }\n");
    script.push_str("    __done({ ok: true, kind: kind, value: json });\n");
    script.push_str("  }, function (err) {\n");
    script.push_str("    __done({ ok: false, error: String((err && err.stack) || err) });\n");
    script.push_str("  });\n");
    script.push_str("})();");
    script
}

wrap_task! {
    struct ExecJs {
        id: u64,
        code: String,
        page_id: Option<u64>,
        reply: std::sync::mpsc::Sender<Value>,
    }

    impl Task {
        fn execute(&self) {
            let Some(frame) = exec_frame(self.page_id) else {
                let err = match self.page_id {
                    Some(id) => format!("no open page {id} to evaluate in"),
                    None => "no active page to evaluate in".to_string(),
                };
                let _ = self.reply.send(json!({ "ok": false, "err": err }));
                return;
            };
            let script = exec_js_script(self.id, &self.code);
            frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
        }
    }
}

/// `/exec_js {code, page_id?}` on the control socket: run the code in a live page and wait for its
/// value. Blocks the calling (control-socket) thread, never CEF's UI thread — the UI task only
/// injects the wrapper, and the page answers asynchronously through `/exec_js_result`.
pub fn exec_js_on_ui(code: &str, page_id: Option<u64>) -> Value {
    let id = EXEC_SEQ.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = std::sync::mpsc::channel();
    exec_pending()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id, tx.clone());
    let mut task = ExecJs::new(id, code.to_string(), page_id, tx);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    let result = rx.recv_timeout(EXEC_TIMEOUT);
    // `complete_exec_js` removes the entry when a page answers; the UI task's own early refusal
    // (no page) and a timeout leave it here, so always drop it once the wait ends.
    exec_pending()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id);
    match result {
        Ok(value) => value,
        Err(_) => {
            json!({ "ok": false, "err": format!("exec_js timed out after {EXEC_TIMEOUT:?}") })
        }
    }
}

/// A page's `/exec_js_result`: hand the value to the waiting `/exec_js` caller.
pub fn complete_exec_js(value: &Value) -> String {
    let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
    let payload = if value.get("ok").and_then(Value::as_bool) == Some(true) {
        let kind = value.get("kind").and_then(Value::as_str).unwrap_or("json");
        let raw = value.get("value").cloned().unwrap_or(Value::Null);
        let result = match kind {
            "undefined" => Value::Null,
            "string" => raw,
            _ => raw
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .unwrap_or(raw),
        };
        let mut answer = json!({ "ok": true, "result": result });
        if kind == "undefined" {
            answer["undefined"] = json!(true);
        }
        answer
    } else {
        json!({
            "ok": false,
            "err": value.get("error").and_then(Value::as_str).unwrap_or("exec_js failed"),
        })
    };
    let waiter = exec_pending()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id);
    if let Some(tx) = waiter {
        let _ = tx.send(payload);
    }
    r#"{"ok":true}"#.to_string()
}

/// What the rail should draw: one entry per tab, in strip order, plus the geometry the config asks for.
///
/// `rail_state` remains for the scrollbar's geometry read and external probes; the rail itself
/// receives this same snapshot pushed by [`rail_apply_script`] instead of asking for it.
pub fn rail_state(browser: Option<&Browser>) -> String {
    let Some(strip) = browser.and_then(strip_of) else {
        return r#"{"ok":false,"err":"no strip"}"#.to_string();
    };
    rail_state_of(&strip).to_string()
}

/// The single rail snapshot for one strip: the browser process owns it, pages only render it.
fn rail_state_of(strip: &Strip) -> Value {
    let active = strip.active.get();
    let tabs: Vec<Value> = strip
        .tabs
        .borrow()
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let colour_of = |id: i32| {
                COLOURS
                    .with(|c| c.borrow().get(&id).cloned())
                    .unwrap_or_default()
            };
            let colour = tab
                .browser()
                .map(|b| b.identifier())
                .map(colour_of)
                .unwrap_or_default();
            // The console's own surfaces, as it last published them. Every page's rail draws from this
            // copy, so an inactive console chip still shows what it holds.
            let id = tab.browser().map(|b| b.identifier()).unwrap_or(-1);
            let (sections, view) = SECTIONS
                .with(|s| s.borrow().get(&id).cloned())
                .map(|(parts, view)| (Value::Array(parts), Value::String(view)))
                .unwrap_or((Value::Null, Value::Null));
            json!({
                "index": index,
                "page_id": tab.pane().page_id.get(),
                "title": tab.pane().title.borrow().clone(),
                "colour": colour,
                "active": index == active,
                "sections": sections,
                "view": view,
            })
        })
        .collect();
    let geometry = RAIL_GEOMETRY
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .unwrap_or_default();
    json!({ "ok": true, "tabs": tabs, "geometry": Value::Object(geometry) })
}

/// The script that hands the complete rail snapshot to one page in a single call. The page never
/// asks for this state: a change is pushed to every tab, and a page load gets it on `on_load_end`.
fn rail_apply_script(strip: &Strip) -> String {
    let payload = rail_state_of(strip).to_string();
    let quoted = serde_json::to_string(&payload).unwrap_or_else(|_| "\"\"".to_string());
    format!("window.__skiff_rail_apply && window.__skiff_rail_apply(JSON.parse({quoted}))")
}

/// The console's surfaces, for the omnibar's `console ` command: the list the console published in
/// `/sections`, in the console's own order. Nothing here sorts it — fixed order is the contract.
pub fn console_sections(browser: Option<&Browser>) -> String {
    let Some(strip) = browser.and_then(strip_of) else {
        return r#"{"ok":false,"err":"no strip"}"#.to_string();
    };
    let tabs = strip.tabs.borrow();
    let Some(tab) = tabs.iter().find(|tab| tab.url().starts_with(CONSOLE)) else {
        return r#"{"ok":false,"err":"no console tab"}"#.to_string();
    };
    let id = tab.browser().map(|b| b.identifier()).unwrap_or(-1);
    drop(tabs);
    let (sections, view) = SECTIONS
        .with(|s| s.borrow().get(&id).cloned())
        .unwrap_or((Vec::new(), String::new()));
    if sections.is_empty() {
        return r#"{"ok":false,"err":"console has not published its surfaces"}"#.to_string();
    }
    json!({ "ok": true, "sections": sections, "view": view }).to_string()
}

/// Show the console tab and switch it to `view`: what the omnibar's `console ` command picks.
///
/// `browser` is `Some` when the request came from a console page (`__skiff_invoke`), so its own
/// strip is the one. A daemon frame (`/console_view` from the CLI) carries no browser: find the
/// strip that holds the console tab instead.
pub fn console_view(browser: Option<&Browser>, view: &str) -> String {
    let strip = match browser {
        Some(browser) => match strip_of(browser) {
            Some(strip) => strip,
            None => return r#"{"ok":false,"err":"no strip"}"#.to_string(),
        },
        None => match STRIPS.with(|strips| {
            strips
                .borrow()
                .iter()
                .find(|strip| {
                    strip
                        .tabs
                        .borrow()
                        .iter()
                        .any(|tab| tab.url().starts_with(CONSOLE))
                })
                .cloned()
        }) {
            Some(strip) => strip,
            None => return r#"{"ok":false,"err":"no console window"}"#.to_string(),
        },
    };
    let found = strip
        .tabs
        .borrow()
        .iter()
        .position(|tab| tab.url().starts_with(CONSOLE));
    let Some(index) = found else {
        strip.open(CONSOLE, true, 0);
        return json!({ "ok": true, "opened": true, "view": "index" }).to_string();
    };
    strip.show(index);
    let frame = strip.tabs.borrow()[index]
        .browser()
        .and_then(|b| b.main_frame());
    if let Some(frame) = frame {
        let literal = serde_json::Value::String(view.to_string()).to_string();
        let code = format!("window.__skiff_set_view && window.__skiff_set_view({literal})");
        frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
    }
    json!({ "ok": true, "view": view }).to_string()
}

/// The window's title line: the instance tag (`skiff` for main, `skiff N` for sidecar N) and the
/// page's title.
///
/// Not decoration. A CEF window arrives on X11 with an empty WM_CLASS, so under niri it has no
/// `app_id`, and its `pid` is xwayland-satellite rather than this process -- neither field can answer
/// "is skiff already open". The title is the one handle both sides control: the instance number is
/// the window's identity for the compositor, the launcher and the raise seam, and the page title is
/// what a window list should read like.
pub fn window_title(page: &str, instance: u32) -> String {
    let head = if instance == 0 {
        "skiff".to_string()
    } else {
        format!("skiff {instance}")
    };
    if page.trim().is_empty() || page == "untitled" {
        head
    } else {
        format!("{head} — {page}")
    }
}

/// A segment was clicked: show that tab.
pub fn rail_activate(browser: Option<&Browser>, index: u64) {
    if let Some(strip) = browser.and_then(strip_of) {
        strip.show(index as usize);
    }
}

/// A page says what colour it is. Recorded by browser id and the rail is poked — a colour arrives
/// after the tab that owns it, so this is also the moment a new segment can finally be drawn right.
pub fn page_colour(browser: Option<&Browser>, colour: &str) {
    let Some(browser) = browser else { return };
    let id = browser.identifier();
    COLOURS.with(|c| {
        c.borrow_mut().insert(id, colour.to_string());
    });
    if let Some(strip) = strip_of(browser) {
        strip.notify();
    }
}

/// The chrome's numbers moved — a config write, the only thing that can move them: every tab gets
/// its strip's rail snapshot and the rest of the chrome poke, hidden ones included, because a hidden
/// tab is one switch away from being the tab you are looking at and must already be right when it
/// arrives.
pub fn chrome_changed() {
    notify_all();
}

/// The console says what its surfaces are, and which one is current: recorded by browser id, then the
/// rail is poked so every chip is redrawn with the interior it now knows.
///
/// This is the half the rail could not have: the console draws its own rail while it is the tab on
/// screen, but a chip must read as an index — several colours inside one block — even while another tab
/// is on screen. The list is published rather than duplicated, so the console stays the one place that
/// decides what its surfaces are called and what colour each one wears.
pub fn set_sections(browser: Option<&Browser>, sections: Vec<Value>, view: &str) {
    let Some(browser) = browser else { return };
    let id = browser.identifier();
    SECTIONS.with(|s| {
        s.borrow_mut().insert(id, (sections, view.to_string()));
    });
    if let Some(strip) = strip_of(browser) {
        strip.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_hints_follow_the_installed_keymap() {
        set_keybindings(&json!({}));
        let html = error_hints();
        assert!(html.contains("f reloads this page"), "{html}");
        assert!(html.contains("z closes this page"), "{html}");

        set_keybindings(&json!({ "keybindings": { "g": "reload", "x": "close" } }));
        let html = error_hints();
        assert!(html.contains("g reloads this page"), "{html}");
        assert!(html.contains("x closes this page"), "{html}");
        assert!(!html.contains("f reloads this page"), "{html}");
        assert!(!html.contains("z closes this page"), "{html}");
        set_keybindings(&json!({}));
    }

    #[test]
    fn key_claim_flags_are_per_browser() {
        set_editable(9001, true);
        set_editable(9002, false);
        assert!(
            editable(9001),
            "the focused console tab reports itself editable"
        );
        assert!(!editable(9002), "a page in another tab keeps its keys");
        set_editable(9001, false);
        set_session_open(9003, true);
        assert!(session_open(9003));
        assert!(!session_open(9004));
        set_session_open(9003, false);
    }

    #[test]
    fn pinned_page_reload_and_fragment_stay_but_links_leave() {
        assert!(same_document(
            "https://example.org/a",
            "https://example.org/a"
        ));
        assert!(same_document(
            "https://example.org/a#one",
            "https://example.org/a#two"
        ));
        assert!(same_document("about:blank", "https://example.org/a"));
        assert!(same_document("", "https://example.org/a"));
        assert!(same_document(
            "data:text/html;charset=utf-8,%3Chtml%3E",
            "https://example.org/a"
        ));
        assert!(!same_document(
            "https://example.org/a",
            "https://example.org/b"
        ));
        assert!(!same_document(
            "https://example.org/a",
            "https://example.org/a?page=2"
        ));
    }

    #[test]
    fn closed_pages_restore_in_reverse_order_and_stay_bounded() {
        CLOSED.with(|stack| stack.borrow_mut().clear());
        remember_closed(0, "https://ignored.example/");
        remember_closed(11, "");
        assert_eq!(take_closed(), None);
        remember_closed(11, "https://one.example/");
        remember_closed(22, "https://two.example/");
        remember_closed(33, "https://three.example/");
        assert_eq!(take_closed(), Some((33, "https://three.example/".into())));
        assert_eq!(take_closed(), Some((22, "https://two.example/".into())));
        assert_eq!(take_closed(), Some((11, "https://one.example/".into())));
        assert_eq!(take_closed(), None);
        for id in 1..=40 {
            remember_closed(id, "https://many.example/");
        }
        let mut count = 0;
        let mut ids = Vec::new();
        while let Some((id, _)) = take_closed() {
            count += 1;
            ids.push(id);
        }
        assert_eq!(count, 32);
        assert_eq!(ids.first(), Some(&40));
        assert_eq!(ids.last(), Some(&9));
        CLOSED.with(|stack| stack.borrow_mut().clear());
    }

    #[test]
    fn error_page_round_trips_the_failed_url() {
        let url = "https://mp.weixin.qq.com/s/ScXyvJxZ7ZoaTYToj4H5DA?a=1&b=2";
        let page = error_page(url, "ERR_CONNECTION_CLOSED", Errorcode::CONNECTION_CLOSED);
        assert_eq!(error_page_failed_url(&page).as_deref(), Some(url));
        assert_eq!(error_page_failed_url("https://example.com/"), None);
        assert_eq!(
            error_page_failed_url("data:text/html;charset=utf-8,%3Chtml%3E"),
            None
        );
    }

    #[test]
    fn the_rail_push_carries_its_snapshot_inline() {
        let strip = Strip {
            window: Rc::new(RefCell::new(None)),
            tabs: RefCell::new(Vec::new()),
            active: Cell::new(0),
            focused: Cell::new(false),
            registration: RefCell::new(None),
            instance: Rc::new(Cell::new(0)),
            active_page: Cell::new(0),
            hold: 1,
        };
        let script = rail_apply_script(&strip);
        let prefix = "window.__skiff_rail_apply && window.__skiff_rail_apply(JSON.parse(";
        assert!(script.starts_with(prefix), "{script}");
        assert!(script.ends_with("))"), "{script}");
        let quoted = &script[prefix.len()..script.len() - 2];
        let payload: String =
            serde_json::from_str(quoted).expect("the payload is a JSON string literal");
        let state: Value = serde_json::from_str(&payload).expect("the payload is a JSON snapshot");
        assert_eq!(state["ok"], json!(true));
        assert_eq!(state["tabs"], json!([]));
        assert!(state["geometry"].is_object(), "{state}");
    }
}
