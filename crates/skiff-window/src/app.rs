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
//! A window holds a **strip** of tabs, and a tab is a browser view: the console is one tab among them,
//! because the console is a page (ADR-0006). Switching is `set_visible` — every tab keeps its browser
//! alive and its scroll position, which is the whole difference between a tab and a reload. `z` closes
//! the tab; the last one closing closes the window; the process ends with the last window.
//!
//! Windows also exist *outside* a strip (swarm mode, `Alt+s`): one page, one window, no tabs. Same
//! objects — a strip of one whose strip nothing draws.
//!
//! **One process holds all of them.** A second window is not a second browser process: it is a request
//! (`/window_open`) over the control socket in [`crate::host`], answered here on the UI thread. That is
//! what one profile buys — every window of this process shares one cookie jar, one login, one
//! `localStorage` — and it is also the only shape CEF has: chromium's `ProcessSingleton` refuses a
//! second process on the same profile, which is what the `cef-cache/w<pid>` workaround used to be for.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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

/// A page session is open (hints up, or the omnibar focused): the keys skiff would otherwise take
/// (`s`, `d`, `e`) belong to the page until the page says the session ended. Cleared by `/session_done`,
/// by a load, or by the next session.
///
/// Tracked per browser (CEF's browser identifier), not one global flag: hiding a tab with the index
/// (or opening the omnibar on the console) must not keep the keys from another tab forever.
static SESSION_OPEN: Mutex<Option<std::collections::HashMap<i32, bool>>> = Mutex::new(None);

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

fn editable(browser: i32) -> bool {
    flag(&EDITABLE, browser)
}

fn set_editable_flag(browser: i32, value: bool) -> bool {
    set_flag(&EDITABLE, browser, value);
    value
}

// Effective keymap overrides from config `keybindings`, installed at browser start and on every
// `/config_changed` push. `None` means "not installed yet": the pure default table answers.
thread_local! {
    static KEYMAP: RefCell<Option<Vec<((u8, bool), &'static str)>>> = const { RefCell::new(None) };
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
            if enabled {
                if let Some(filter) = rule.get("filter").and_then(Value::as_str) {
                    filters.push(filter.to_string());
                }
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
    slot.as_ref().is_some_and(|rules| rules.blocks(url, resource_type))
}

/// The console's address. It is a page like any other, so it is also an ordinary tab.
pub const CONSOLE: &str = "skiff://panel/";

/// The one call that tells a page's chrome to redraw itself: the rail re-asks what the strip holds, and
/// the scrollbar re-asks the numbers it was drawn from. Both are the strip, so one call moves both.
const CHROME_POKE: &str =
    "window.__skiff_rail_poke && window.__skiff_rail_poke(); \
     window.__skiff_scroll_poke && window.__skiff_scroll_poke(); \
     window.__skiff_hint_poke && window.__skiff_hint_poke(); \
     window.__skiff_omnibar_poke && window.__skiff_omnibar_poke(); \
     window.__skiff_help_poke && window.__skiff_help_poke(); \
     window.__skiff_statusbar_poke && window.__skiff_statusbar_poke()";

/// The console must not open with its filter box holding the keyboard: switching to a tab makes CEF
/// restore focus to the control that had it, and a reader who pressed `a` meant "show the index",
/// not "start typing". Blur after the focus pass has settled, so the view's own `set_focus` cannot
/// put the caret back.
const CONSOLE_BLUR: &str =
    "setTimeout(() => { const el = document.activeElement; \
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

    /// When `y` was pressed, while the sequence waits for its second key. A cell rather than a bool:
    /// the wait is finite, and a sequence that outlived its moment must not swallow the next key.
    static YANK_AT: Cell<Option<std::time::Instant>> = const { Cell::new(None) };

    /// The page the reader is looking at, across every window in this process (`0` = none yet).
    ///
    /// One browser process owns every window, so this is a fact it can answer — unlike mudra's
    /// extension, which could only remember the row the console clicked because the browser lived in
    /// other processes. Switching to the console tab does not clear it: the index is looked at *from*
    /// the console while the page it names is still the last one on screen, and a list that forgets
    /// its active row the moment it is opened says nothing at all. It moves on any page becoming the
    /// visible pane of a window (tab switch, focus pane, load, window activation) and clears when that
    /// page goes away.
    static ACTIVE_PAGE: Cell<u64> = const { Cell::new(0) };

    /// Pages by recency of viewing, most recent first — the order `p` lists live pages in and
    /// `x`/`c` (with `Alt+j`/`Alt+k`) walk. Every page becoming the visible pane touches it through
    /// `set_active_page`; the console (page id 0) is never in it.
    static RECENT: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };

    /// True only while an `x`/`c` step is showing the tab it picked. A step must not promote the
    /// page it lands on to the head of `RECENT`: with a stable order the next press walks on to the
    /// next older tab instead of bouncing between the last two.
    static STEPPING: Cell<bool> = const { Cell::new(false) };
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
    /// The title the page last announced. The rail shows it on hover, and asking the browser for it
    /// would be a round trip into a renderer for a string we were already told.
    title: RefCell<String>,
    /// The address whose load failed, while the pane is showing our error page. `reload` re-navigates
    /// to this instead of reloading the `data:` error document, and a successful other navigation
    /// clears it.
    failed_url: RefCell<Option<String>>,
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
    fn new(view: BrowserView, url: &str, id: PaneId, page_id: u64) -> Self {
        Pane {
            view,
            url: url.to_string(),
            title: RefCell::new(String::new()),
            failed_url: RefCell::new(None),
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

/// One tab: the window's whole area, divided among one or more **panes**.
///
/// A tab with one pane is an ordinary tab. A tab with several is the tiled case: the panes share the
/// area side by side, each with its own browser, and the tab's band in the indicator subdivides to match
/// (ADR-0006). `focused` is the pane that has the keys.
struct Tab {
    panes: Vec<Pane>,
    focused: Cell<usize>,
}

impl Tab {
    fn new(view: BrowserView, url: &str, id: PaneId, page_id: u64) -> Self {
        Tab {
            panes: vec![Pane::new(view, url, id, page_id)],
            focused: Cell::new(0),
        }
    }

    /// The pane that has the keys. Always valid: a tab is never empty (the last pane closes the tab).
    fn pane(&self) -> &Pane {
        &self.panes[self.focused.get().min(self.panes.len().saturating_sub(1))]
    }

    fn url(&self) -> &str {
        &self.panes[0].url
    }

    fn browser(&self) -> Option<Browser> {
        self.pane().browser()
    }

    fn holds(&self, id: i32) -> bool {
        self.panes.iter().any(|pane| pane.has(id))
    }
}

/// One window's tabs, in strip order. `active` is the index that is visible.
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
    /// The console's visible tab is not a page, so switching to it keeps whatever was active before
    /// (see `ACTIVE_PAGE`): the index must still mark the page the reader came from.
    fn report_active(&self) {
        let id = self.visible_page();
        if id != 0 {
            set_active_page(id);
        }
    }
    /// The tab that holds this browser.
    fn index_of(&self, browser: &Browser) -> Option<usize> {
        let id = browser.identifier();
        self.tabs.borrow().iter().position(|tab| tab.holds(id))
    }

    /// Nothing but the chosen tab is visible. A hidden tab keeps its browsers, their history and their
    /// scroll positions — that is the point of a tab.
    fn show(&self, index: usize) {
        let tabs = self.tabs.borrow();
        if index >= tabs.len() {
            return;
        }
        for (i, tab) in tabs.iter().enumerate() {
            for pane in &tab.panes {
                let view = View::from(&pane.view);
                view.set_visible(i32::from(i == index));
            }
        }
        drop(tabs);
        self.active.set(index);
        self.report_active();
        self.layout();
        if let Some(browser) = self.tabs.borrow()[index].browser() {
            if self.tabs.borrow()[index].url().starts_with(CONSOLE) {
                if let Some(frame) = browser.main_frame() {
                    let code = CefString::from(CONSOLE_BLUR);
                    frame.execute_java_script(Some(&code), None, 0);
                    // The console's active row is pushed on every page change, but a hidden tab may
                    // miss pushes; showing it is the moment to hand it the current mark (and poke
                    // the scroll/return hook) so the highlight can never stay on the previous page.
                    let active = ACTIVE_PAGE.with(|active| active.get());
                    let sync = format!(
                        "window.__skiff_set_active && window.__skiff_set_active({active}); \
                         window.dispatchEvent(new Event('skiff-console-shown'))"
                    );
                    frame.execute_java_script(Some(&CefString::from(sync.as_str())), None, 0);
                }
            }
            if let Some(host) = browser.host() {
                host.set_focus(1);
            }
        }
        self.notify();
    }

    /// Ask CEF to lay the window out again.
    ///
    /// The window is a horizontal box with every child at flex 1, so the division is CEF's: the panes of
    /// a tiled tab share the width, and a resize re-divides without anyone computing rectangles. What is
    /// left here is the nudge — a child that just became visible is not in the previous layout pass.
    fn layout(&self) {
        self.apply_bounds();
        // CEF re-fills a child view on its own layout pass, and that pass runs after the call that made
        // a pane visible (measured: 436 / 873 — the first pane kept its half, the second was refilled).
        // One turn later the same numbers are applied again, after CEF's.
        let Some(strip) = STRIPS.with(|strips| {
            strips
                .borrow()
                .iter()
                .find(|candidate| std::ptr::eq(candidate.as_ref(), self))
                .cloned()
        }) else {
            return;
        };
        let mut task = Relayout::new(strip);
        post_delayed_task(ThreadId::UI, Some(&mut task), 16);
    }

    /// The bounds themselves: equal shares of the window, left to right.
    fn apply_bounds(&self) {
        let Some(window) = self.window.borrow().as_ref().map(retain) else {
            return;
        };
        let bounds = window.bounds();
        let (w, h) = (bounds.width.max(1), bounds.height.max(1));
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.get(self.active.get()) else {
            return;
        };
        let count = tab.panes.len().max(1) as i32;
        for (i, pane) in tab.panes.iter().enumerate() {
            let view = View::from(&pane.view);
            // Equal shares, left to right; the last takes the remainder so the widths add up to the
            // window even when the division is not exact.
            let x = w * i as i32 / count;
            let width = if i as i32 + 1 == count {
                w - x
            } else {
                w / count
            };
            view.set_bounds(Some(&Rect {
                x,
                y: 0,
                width,
                height: h,
            }));
            // A view's bounds are not the browser's: the browser is told to re-read its view, and a
            // browser that is not told keeps the viewport it had (measured: a pane with 437px of bounds
            // and a page that reported `innerWidth` 0).
            if let Some(host) = pane.browser().and_then(|b| b.host()) {
                host.was_resized();
            }
        }
    }

    /// Which pane of the active tab has the keys. `None` when the index names no pane.
    fn focus_pane(&self, pane: usize) {
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.get(self.active.get()) else {
            return;
        };
        if pane >= tab.panes.len() {
            return;
        }
        tab.focused.set(pane);
        if let Some(host) = tab.panes[pane].browser().and_then(|b| b.host()) {
            host.set_focus(1);
        }
        drop(tabs);
        self.report_active();
        self.notify();
    }

    /// Split the active tab: `url` becomes a second (third, …) pane beside the current one, and takes
    /// the keys. Tiling is per tab, not per window, which is what makes "one tab, several pages" a tab.
    fn tile(&self, url: &str) -> Option<usize> {
        let index = self.active.get();
        let (view, id) = make_view(&self.window, url)?;
        if let Some(window) = self.window.borrow().as_ref() {
            let mut child = View::from(&view);
            window.add_child_view(Some(&mut child));
            child.set_visible(0);
        }
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.get_mut(index)?;
        tab.panes.push(Pane::new(view, url, id, 0));
        let added = tab.panes.len() - 1;
        tab.focused.set(added);
        drop(tabs);
        self.show(index);
        Some(added)
    }

    /// Poke the chrome in **every tab**, not only the visible one: each tab draws its own copy of the
    /// rail, and a hidden tab left un-poked paints stale geometry/active marks the instant it is shown
    /// — the flicker the rail had when jumping from the index to another page. With every copy kept
    /// current, switching tabs only flips visibility; the rail.js side also updates its chip nodes in
    /// place instead of rebuilding them, so there is no repaint to see.
    fn notify(&self) {
        let tabs = self.tabs.borrow();
        let frames: Vec<_> = tabs
            .iter()
            .flat_map(|tab| tab.panes.iter())
            .filter_map(|pane| pane.browser())
            .filter_map(|browser| browser.main_frame())
            .collect();
        drop(tabs);
        let code = CefString::from(CHROME_POKE);
        for frame in frames {
            frame.execute_java_script(Some(&code), None, 0);
        }
    }

    /// A new tab, added to the window if the window exists yet. Returns its index.
    ///
    /// `page_id` is the store row this tab is opening for (`/reopen`, session restore, `/focus_page`
    /// on an unheld row), named at pane creation so the first `/page_open` carries it — the URL is
    /// not the identity and there is no URL-keyed revive table to race with.
    fn open(&self, url: &str, foreground: bool, page_id: u64) -> Option<usize> {
        let (view, id) = make_view(&self.window, url)?;
        if let Some(window) = self.window.borrow().as_ref() {
            let mut child = View::from(&view);
            window.add_child_view(Some(&mut child));
            child.set_visible(0);
        }
        let mut tabs = self.tabs.borrow_mut();
        tabs.push(Tab::new(view, url, id, page_id));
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
    /// **index** surface (`page`), not wherever the console was left (setting/hook/…).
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
            .map(|tab| tab.pane().page_id.get())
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

    /// Say what this window holds: one row per browser that knows its page, plus whether a console tab
    /// is among them. Called whenever that changes — a `/page_open` answer, a tab closing, a tab
    /// opening, an activation. It is the inventory's only source of truth, so it is sent often and is
    /// three numbers per tab.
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
                for pane in &tab.panes {
                    let Some(browser) = pane.browser() else { continue };
                    let page = pane.page_id.get();
                    if page != 0 {
                        pages.push((page, format!("w{}", browser.identifier())));
                    }
                }
            }
        }
        crate::trace(&format!(
            "window {id} reports {} page(s), console {console}",
            pages.len()
        ));
        if registry.update(&id, pages.clone(), console) {
            return;
        }
        // Not registered any more (the daemon dropped the registration — a failed frame does that, and
        // so does a daemon restart). A window nobody can route to is a window whose rows do nothing, so
        // register again rather than keep publishing into nothing.
        let fresh = registry.register(std::process::id(), sink());
        registry.update(&fresh, pages, console);
        *self.registration.borrow_mut() = Some(fresh);
    }
}

// Apply the tiling again, one UI turn later than CEF's own layout pass.
wrap_task! {
    struct Relayout {
        strip: Rc<Strip>,
    }

    impl Task {
        fn execute(&self) {
            self.strip.apply_bounds();
        }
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

/// Raise the window that holds `target_id` (`w7`) and activate that tab and pane. The answer is JSON
/// because the frame's caller is a verb, and a verb's answer is what the console reads.
pub fn focus_target(target_id: &str) -> String {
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
                if let Some(pane) = tab.panes.iter().position(|p| p.has(id)) {
                    return Some((strip.clone(), index, pane));
                }
            }
        }
        None
    });
    let Some((strip, index, pane)) = hit else {
        return json!({ "ok": false, "err": format!("no window holds {target_id}") }).to_string();
    };
    strip.show(index);
    strip.focus_pane(pane);
    // The compositor's half: a tab activated inside a window the user is not looking at is not a
    // raised page. `bring_to_top` first, then `activate`, so the stack and the focus agree.
    if let Some(window) = strip.window.borrow().as_ref().map(retain) {
        window.bring_to_top();
        window.activate();
    }
    strip.publish();
    json!({ "ok": true, "tab": index, "pane": pane }).to_string()
}

thread_local! {
    /// Page ids being moved from a nest tab to a swarm window, with the url to open the new window
    /// on: their old browser closes asynchronously, and do_close opens the swarm window after the
    /// tab is actually gone, so it is not a close of the page (no `/page_close`, no forget).
    static MOVING: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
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
    let mut settings = BrowserSettings::default();
    settings.background_color = 0xFFFF_FFFF;
    settings
}

/// A browser view for `url`, owned by nothing yet: the caller adds it to a window or to a strip.
///
/// The returned [`PaneId`] is the pane's half of the same fact the client holds: CEF makes the browser
/// asynchronously, so the id is not knowable here — it is written into this slot from `on_after_created`,
/// before any load, any title and any close can ask for it.
fn make_view(window: &WindowSlot, url: &str) -> Option<(BrowserView, PaneId)> {
    let id: PaneId = Rc::new(Cell::new(0));
    let mut client = SkiffClient::new(window.clone(), id.clone());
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
            let Some(event) = event else { return 0 };
            // RAWKEYDOWN is the pre-IME press. Swallowing CHAR as well would eat the key entirely.
            if event.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            let alt = event.modifiers & ALT_DOWN != 0;
            let shift = event.modifiers & SHIFT_DOWN != 0;
            let ctrl = event.modifiers & CONTROL_DOWN != 0;
            // Ctrl and Meta stay the page's (and the compositor's) except for Ctrl+i, which opens
            // or closes this tab's DevTools; Alt is ours because the strip needs keys no page can
            // claim.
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
            let mut key = event.character as u8;
            // CEF's Linux pre-key event carries the unshifted character for RAWKEYDOWN while still
            // reporting SHIFT_DOWN (`Shift+z` arrived as char 122, mods=2, winvk=90). Restore the
            // shifted glyph so the uppercase bindings (`Z`, `S`, `O`, `D`, `E`, `G`, …) mean what
            // the keymap says.
            if shift && key.is_ascii_lowercase() {
                key = key.to_ascii_uppercase();
            }
            // A `y` waiting for its second key takes this one — and only if it is one of the two. Any
            // other key acts as if the sequence had never started: a swallowed keystroke reads as a
            // broken keyboard, and the wait has expired by then, so nothing stays pending for ever.
            if !alt
                && !claimed
                && !typing
                && let Some(what) = waiting_yank(key)
            {
                return i32::from(yank_now(browser, what));
            }
            let Some(action) = live_action(key, alt, claimed, typing) else {
                return 0;
            };
            let hit = match action {
                Action::Console => console(browser),
                Action::ConsoleMenu => menu(browser),
                Action::StepTab(by) => step_tab(browser, by),
                Action::Session(call) => session(browser, call),
                Action::Close => close(browser),
                Action::CloseUnread => close_without_reading(browser),
                Action::Scroll(mv) => scroll(browser, mv),
                Action::History(by) => history(browser, by),
                Action::Reload => reload(browser),
                Action::Focus => call(browser, FOCUS_FIELD),
                Action::Export => call(browser, session::EXPORT_MD),
                Action::FillPassword => call(browser, FILL_PASSWORD_CALL),
                Action::Yank => {
                    YANK_AT.with(|at| at.set(Some(std::time::Instant::now())));
                    true
                }
                Action::Help => help(browser),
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
    Close,
    /// Capital `Z`: close the tab without marking the page read.
    CloseUnread,
    Scroll(Move),
    /// History, by `-1` (back) or `+1` (forward).
    History(i32),
    Reload,
    /// Put the caret in the page's first field (`i`).
    Focus,
    /// Write the page out as markdown (`m`).
    Export,
    /// Ask the extension host for this site's credentials and fill the login form (`b`).
    FillPassword,
    /// `y`: the first key of a two-key sequence (`yy` address, `yt` title).
    Yank,
    /// `?`: the keymap help overlay.
    Help,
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
/// puts it in a new tab of this window, Alt in a window of its own — which is what makes swarm mode a
/// modifier rather than a mode switch. `a` is one toggle: from a page to the index, from the index back
/// to the page that was showing (ADR-0006) — and `Alt+a` lists the surfaces of the index.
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
/// - `?` shows the keymap (reads `/keymap`), `m` exports the page as markdown, `yy`/`yt` copy its address
///   or title.
///
/// What is deliberately not here: `t` (mudra's tag prompt — tags are the console's, and `a` is the way
/// there), `P` (its old page list — lowercase `p` now lists the open pages through the omnibar), `M` (back to a markdown document's source — `markdown.js` does not keep it), and the digit
/// prefix (`30g`), which needs a count that outlives one keypress. `t` for tiling is not mudra's `t` and
/// stays unbound until the geometry works (ADR-0009).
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
        (b'S', true) => Action::Session(session::HINT_TAB_BG),
        (b's', true) => Action::Session(session::HINT_WINDOW),
        (b'O', true) => Action::Session(session::HINT_SWARM_BG),
        (b'W', true) => Action::Session(session::HINT_SWARM_BG),
        (b'o', false) => Action::Session(session::OMNIBAR),
        (b'o', true) => Action::Session(session::OMNIBAR_WINDOW),
        (b'q', false) => Action::Session(session::OMNIBAR),
        (b'O', false) => Action::Session(session::OMNIBAR_TAB),
        (b'Q', false) => Action::Session(session::OMNIBAR_TAB),
        // The open pages across every window, as an omnibar list with the window-mode marker.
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
        (b'b', false) => Action::FillPassword,
        (b'y', false) => Action::Yank,
        (b'z', false) => Action::Close,
        (b'Z', false) => Action::CloseUnread,
        // `?` is Shift+/ on a US layout; `event.character` carries the shifted glyph already.
        (b'?', false) => Action::Help,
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

/// Install config `keybindings` overrides. Called before the message loop starts (from `/config`)
/// and on every `/config_changed` push. An overridden action answers only its override keys; every
/// other action keeps the defaults from `skiff-keys`.
pub fn set_keybindings(config: &Value) {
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
        "hintWindow" => Action::Session(session::HINT_WINDOW),
        "hintSwarmBg" => Action::Session(session::HINT_SWARM_BG),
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
        "fillPassword" => Action::FillPassword,
        "yank" => Action::Yank,
        "close" => Action::Close,
        "closeUnread" => Action::CloseUnread,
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

/// The second key of a `y` sequence: `yy` copies the page's address, `yt` its title.
///
/// A table of its own rather than a row in [`shortcut`], because the first key is the only one that can
/// be decided without knowing what came before it.
pub fn yank(key: u8) -> Option<Yank> {
    Some(match key {
        b'y' => Yank::Url,
        b't' => Yank::Title,
        _ => return None,
    })
}

/// What a `y` sequence's second key names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yank {
    Url,
    Title,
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
        HintWindow,
        HintSwarmBg,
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
                Session::Hint => "window.__skiff_hint && window.__skiff_hint(\"here\")",
                Session::HintTab => "window.__skiff_hint && window.__skiff_hint(\"tab\")",
                Session::HintTabBg => "window.__skiff_hint && window.__skiff_hint(\"tab-bg\")",
                Session::HintWindow => "window.__skiff_hint && window.__skiff_hint(\"window\")",
                Session::HintSwarmBg => "window.__skiff_hint && window.__skiff_hint(\"swarm-bg\")",
                Session::Omnibar => "window.__skiff_omnibar && window.__skiff_omnibar(\"open\")",
                Session::OmnibarTab => "window.__skiff_omnibar && window.__skiff_omnibar(\"tab\")",
                Session::OmnibarWindow => "window.__skiff_omnibar && window.__skiff_omnibar(\"window\")",
                Session::Command => "window.__skiff_omnibar && window.__skiff_omnibar(\"command\")",
                Session::Pages => "window.__skiff_omnibar && window.__skiff_omnibar(\"pages\")",
            }
        }

        /// The same session for a page that must not be navigated away from: in place becomes a tab,
        /// and a window stays a window.
        pub fn beside(self) -> Self {
            match self {
                Session::Hint | Session::HintTab => Session::HintTab,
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
    pub const HINT_WINDOW: Session = Session::HintWindow;
    pub const HINT_SWARM_BG: Session = Session::HintSwarmBg;
    pub const OMNIBAR: Session = Session::Omnibar;
    pub const OMNIBAR_TAB: Session = Session::OmnibarTab;
    pub const OMNIBAR_WINDOW: Session = Session::OmnibarWindow;
    pub const COMMAND: Session = Session::Command;
    pub const PAGES: Session = Session::Pages;

    /// `m`: the page as markdown. `markdown.js` walks the DOM and the daemon writes the file — the page
    /// half is here, and it is not a key session: nothing about the page's keys changes while it runs.
    pub const EXPORT_MD: &str = "window.__skiff_export && window.__skiff_export()";
}

/// `i`: the caret in the page's first field. Installed with `editable.js`, which owns the judgement of
/// what a field is, so `i` cannot focus something `take()` would not yield to.
const FOCUS_FIELD: &str = "window.__skiff_focus_field && window.__skiff_focus_field()";

/// `b`: the page asks `/fill_password` and fills the login form; the browser process runs the ask
/// on a worker thread so the UI stays responsive while a password manager unlocks.
const FILL_PASSWORD_CALL: &str = "window.__skiff_fill_password && window.__skiff_fill_password()";

/// `?`: the page-side keymap overlay. Like hints, the session flag is held until the page's
/// overlay says it closed (`/session_done`), so the keys it shows cannot scroll the page under it.
const HELP_CALL: &str = "window.__skiff_help && window.__skiff_help()";

fn devtools(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let Some(host) = browser.host() else {
        return false;
    };
    if host.has_dev_tools() != 0 {
        host.close_dev_tools();
    } else {
        // No window_info: CEF opens DevTools in its default manner (docked to this browser).
        host.show_dev_tools(None, None, None, None);
    }
    true
}

fn help(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    set_session_open(browser.identifier(), true);
    frame.execute_java_script(Some(&CefString::from(HELP_CALL)), None, 0);
    true
}

/// How long a `y` waits for its second key, in milliseconds. `sequence { timeout }`'s default; the
/// config reaches every window from the daemon, and a key sequence is the one thing that cannot wait
/// for a round trip to ask.
const SEQUENCE_WAIT: std::time::Duration = std::time::Duration::from_millis(1200);


/// Start a session in the page. The scripts are installed with the page's context (`ipc::HINTS`,
/// `ipc::OMNIBAR`), so this is one call — and until the page reports the session over, its keys are the
/// page's to read.
///
/// The console is the one page that never navigates, so an in-place session started there is moved to
/// the next destination that is not this tab: `s` and `S` both open a tab, `Alt+s` still opens a window.
/// The rule is here, once, because the page cannot see the strip and the key table cannot see the page.
fn session(browser: Option<&mut Browser>, kind: session::Session) -> bool {
    let Some(browser) = browser else {
        return false;
    };
    let kind = if strip_of(browser).is_some_and(|strip| strip.on_console()) {
        kind.beside()
    } else {
        kind
    };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    set_session_open(browser.identifier(), true);
    frame.execute_java_script(Some(&CefString::from(kind.call())), None, 0);
    true
}

fn console(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let Some(strip) = strip_of(&browser) else { return false };
    if strip.on_console() {
        // `a` on the index returns to the page that was showing (the selected/active page; hints
        // update it as the reader jumps around).
        let id = ACTIVE_PAGE.with(|active| active.get());
        if id == 0 {
            return false;
        }
        let found = strip
            .tabs
            .borrow()
            .iter()
            .position(|tab| tab.panes.iter().any(|pane| pane.page_id.get() == id));
        let Some(index) = found else { return false };
        strip.show(index);
        true
    } else {
        strip.console();
        true
    }
}

/// `a` lands on the index (the console's first surface, `page`), even when the console tab was last
/// left on another surface such as settings. If the console is still loading, its default surface is
/// already `page`, so the guard only has to avoid throwing before it renders.
const INDEX_CALL: &str = "window.__skiff_set_view && window.__skiff_set_view(\"page\")";

/// `Alt+a`: the console's surfaces as a prefilled `console ` line in the omnibar, from whatever page
/// the reader is on. Nothing here knows their names — the console is the one thing that does.
const CONSOLE_OMNIBAR_CALL: &str =
    "window.__skiff_omnibar && window.__skiff_omnibar(\"console\")";

fn menu(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    let Some(frame) = browser.main_frame() else {
        return false;
    };
    set_session_open(browser.identifier(), true);
    frame.execute_java_script(Some(&CefString::from(CONSOLE_OMNIBAR_CALL)), None, 0);
    true
}

/// The page's report on its focus (`/editable`). Answers with what the window now holds, so a report can
/// be seen to have landed.
pub fn set_editable(browser_id: i32, value: bool) -> bool {
    set_editable_flag(browser_id, value)
}

fn step_tab(browser: Option<&mut Browser>, by: isize) -> bool {
    match browser.and_then(|b| strip_of(&b)) {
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
fn report(browser: &Browser, verb: &str, more: impl FnOnce(&mut serde_json::Map<String, Value>)) -> String {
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

/// A window of its own: swarm mode. The page is alone in it, which is the mode's promise.
pub fn open_window_at(url: &str) {
    open_window(url);
}

/// A window opened *because a row was clicked* (`/reopen`): the url is the row's, and the new pane
/// carries `page_id` from birth so the first load revives that row by id, not by url.
///
/// Returns whether CEF made the window, which is what `/window_open` over the control socket answers.
pub fn open_window_for(url: &str, page_id: Option<u64>) -> bool {
    open_window_with(&[(url.to_string(), page_id)], false, false)
}

/// A swarm window opened in the background (`hintSwarmBg`): the window exists and its page loads,
/// but it is not activated and does not take focus from the window the reader was in. A page already
/// live elsewhere is left where it is — raising it would be the opposite of background.
pub fn open_window_background(url: &str, page_id: Option<u64>) -> bool {
    if let Some(pid) = page_id
        && live_pane(pid).is_some()
    {
        return true;
    }
    open_window_with(&[(url.to_string(), page_id)], false, true)
}

/// A page that is currently in a tab and is being opened as a swarm window (Alt+s on an index row):
/// close the old browser without reporting `/page_close` (the row stays live), then open the swarm
/// window carrying the same page_id. A page already in a swarm window is only raised.
pub fn open_or_move_window(url: &str, page_id: Option<u64>) -> bool {
    if let Some(pid) = page_id {
        if let Some((strip, index, has_console, browser)) = live_pane(pid) {
            if !has_console {
                strip.show(index);
                if let Some(window) = strip.window.borrow().as_ref().map(retain) {
                    window.bring_to_top();
                    window.activate();
                }
                strip.publish();
                return true;
            }
            MOVING.with(|m| m.borrow_mut().push((pid, url.to_string())));
            let _ = browser.host().map(|h| h.try_close_browser());
            return true;
        }
    }
    open_window_for(url, page_id)
}

/// Find the live pane showing `page_id`, its tab index and whether that strip is a nest.
fn live_pane(page_id: u64) -> Option<(Rc<Strip>, usize, bool, Browser)> {
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            for (index, tab) in tabs.iter().enumerate() {
                for pane in &tab.panes {
                    if pane.page_id.get() == page_id {
                        if let Some(browser) = pane.browser() {
                            let has_console = tabs.iter().any(|t| t.url().starts_with(CONSOLE));
                            return Some((strip.clone(), index, has_console, browser));
                        }
                    }
                }
            }
        }
        None
    })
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
                open_window_for(&self.url, self.page_id)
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
pub fn open_on_ui(url: &str, page_id: Option<u64>, tab: bool) -> Value {
    let (reply, answer) = std::sync::mpsc::channel();
    let mut task = Open::new(url.to_string(), page_id, tab, reply);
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
    match browser.and_then(strip_of) {
        Some(strip) => {
            strip.open(url, foreground, page_id.unwrap_or(0));
        }
        // A page outside any strip is a lone window; it gains no tabs, so a tab request there is a
        // window request rather than nothing.
        None => {
            if foreground {
                open_window_for(url, page_id);
            } else {
                open_window_background(url, page_id);
            }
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
pub fn open_tab_in_window(window_id: &str, url: &str, page_id: Option<u64>, foreground: bool) -> bool {
    if let Some(strip) = strip_by_registration(window_id) {
        let made = strip.open(url, foreground, page_id.unwrap_or(0)).is_some();
        if made {
            strip.publish();
        }
        return made;
    }
    if foreground {
        open_window_for(url, page_id)
    } else {
        open_window_background(url, page_id)
    }
}

/// The window an external open should join: the focused one, else the one holding the console, else
/// the first. An external tool has no browser of its own to ask.
fn current_strip() -> Option<Rc<Strip>> {
    STRIPS.with(|strips| {
        let strips = strips.borrow();
        strips
            .iter()
            .find(|strip| strip.focused.get())
            .or_else(|| {
                strips.iter().find(|strip| {
                    strip
                        .tabs
                        .borrow()
                        .iter()
                        .any(|tab| tab.url().starts_with(CONSOLE))
                })
            })
            .or_else(|| strips.first())
            .cloned()
    })
}

/// Open a url as a new tab in the current window, or make a window when none exists. This is what an
/// external open (`skiffd window <url>`, `ensure_window`) asks for; an explicit `Alt+s`/`Alt+o` still
/// calls `/window_open` and gets a swarm window.
pub fn open_tab_or_window(url: &str, page_id: Option<u64>) -> bool {
    if let Some(strip) = current_strip() {
        let made = strip.open(url, true, page_id.unwrap_or(0)).is_some();
        if made {
            strip.publish();
        }
        return made;
    }
    open_window_for(url, page_id)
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
    let Some(strip) = strip_of(browser) else { return };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().flat_map(|tab| tab.panes.iter()).find(|pane| pane.has(id)) {
        *pane.failed_url.borrow_mut() = Some(failed.to_string());
    }
}

fn take_failed_url(browser: &Browser) -> Option<String> {
    let strip = strip_of(browser)?;
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    let pane = tabs.iter().flat_map(|tab| tab.panes.iter()).find(|pane| pane.has(id))?;
    pane.failed_url.borrow_mut().take()
}

fn clear_failed_url(browser: &Browser) {
    let Some(strip) = strip_of(browser) else { return };
    let id = browser.identifier();
    let tabs = strip.tabs.borrow();
    if let Some(pane) = tabs.iter().flat_map(|tab| tab.panes.iter()).find(|pane| pane.has(id)) {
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
    if let Some(url) = take_failed_url(browser) {
        let Some(frame) = browser.main_frame() else { return false };
        let target = CefString::from(url.as_str());
        frame.load_url(Some(&target));
        return true;
    }
    // An error page restored from an old stored `data:` row has no failed_url; recover the address
    // printed in the error document so `f` still retries the page instead of reloading the error.
    if let Some(frame) = browser.main_frame() {
        let current = crate::ipc::userfree_to_string(&frame.url());
        if let Some(url) = error_page_failed_url(&current) {
            let target = CefString::from(url.as_str());
            frame.load_url(Some(&target));
            return true;
        }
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
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(byte) = u8::from_str_radix(&payload[i + 1..i + 3], 16) {
                decoded.push(byte);
                i += 3;
                continue;
            }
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

/// Run a script in the page. For the calls that are one page function and nothing else — `i` and `m` —
/// so neither grows a handler of its own.
fn call(browser: Option<&mut Browser>, code: &str) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else {
        return false;
    };
    frame.execute_java_script(Some(&CefString::from(code)), None, 0);
    true
}

/// The second key of a `y` sequence, if one is waiting and this key is one of its two.
///
/// The wait ends on the next keypress whatever that key is: a sequence is a prefix, not a mode, so a key
/// that is not part of it acts as if the `y` had never been pressed.
fn waiting_yank(key: u8) -> Option<Yank> {
    YANK_AT.with(|at| {
        let since = at.get()?;
        at.set(None);
        if since.elapsed() > SEQUENCE_WAIT {
            return None;
        }
        yank(key)
    })
}

/// Write the page's address (or its title) to the clipboard.
///
/// `navigator.clipboard` needs an activation in the document that asks, and the key was handled in the
/// browser process — this renderer never saw it, so it has none to spend. The textarea and `execCommand`
/// pair is the path that works without one, which is why it is the only path here.
fn yank_now(browser: Option<&mut Browser>, what: Yank) -> bool {
    let value = match what {
        Yank::Url => "location.href",
        Yank::Title => "document.title",
    };
    let label = match what {
        Yank::Url => "url",
        Yank::Title => "title",
    };
    let code = format!(
        "(() => {{ const el = document.createElement('textarea'); el.value = {value}; \
el.style.cssText = 'position:fixed;top:0;left:0;opacity:0'; \
document.body.appendChild(el); el.select(); document.execCommand('copy'); el.remove(); \
window.__skiff_message && window.__skiff_message('copied {label}: ' + {value}) }})()"
    );
    call(browser, &code)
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
    close_browser(&browser, true)
}

/// Capital `Z`: close the tab and report the close as not-a-read.
fn close_without_reading(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    close_browser(&browser, false)
}

/// Close the page this browser shows — `z`/`:q` mark it read (`mark_read`), capital `Z` does not.
fn close_browser(browser: &Browser, mark_read: bool) -> bool {
    let Some(strip) = strip_of(browser) else {
        return false;
    };
    // The console is the window's floor: it never closes, so `z` / `:q` on it does nothing. The
    // console never exits through `z`; the window is closed through the window manager. Every other
    // tab closes tab by tab, and a main window stays with its console; only a window with no console
    // (a swarm one-page window) goes with its last page.
    if strip.on_console() {
        return false;
    }
    let id = browser.identifier();
    // CEF runs do_close asynchronously, so the intent has to live on the pane until then.
    strip
        .tabs
        .borrow()
        .iter()
        .flat_map(|tab| tab.panes.iter())
        .find(|pane| pane.has(id))
        .map(|pane| pane.close_unread.set(!mark_read));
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
                for pane in &tab.panes {
                    if pane.page_id.get() == page_id {
                        if let Some(browser) = pane.browser() {
                            return Some(browser);
                        }
                    }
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
/// `remaining` is the count after the close. A nest always keeps its console (which cannot be closed),
/// so it never reaches zero; a swarm window's one page is its last tab and does.
pub fn closes_window(remaining: usize) -> bool {
    remaining == 0
}

/// Whether the tab at `url` may be closed at all. The console may not: it is the window's floor —
/// the index exists in every window, even one with no pages in it, and `a` finds it there
/// (ADR-0006). `z` on the console does nothing: the console never exits through `z`; closing the
/// main window is the window manager's job. Every nest window holds the console, so the count a
/// `z` closes down to is one, and the window closes through the WM.
pub fn closable(url: &str) -> bool {
    !url.starts_with(CONSOLE)
}

wrap_display_handler! {
    struct Chrome {
        window: WindowSlot,
    }

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(title) = title else { return };
            // The title of our `data:text/html` error document is the error code, not the page's
            // title: ignore it so the row keeps its real title.
            if let Some(browser) = browser.as_ref() {
                if let Some(frame) = browser.main_frame() {
                    if crate::ipc::userfree_to_string(&frame.url()).starts_with("data:text/html") {
                        return;
                    }
                }
            }
            // The window's title is the visible tab's title. A background tab announcing one must not
            // rename the window its neighbour is showing.
            if let Some(browser) = browser.as_ref() {
                let mut page_id = 0u64;
                if let Some(strip) = strip_of(browser) {
                    if let Some(index) = strip.index_of(browser) {
                        let id = browser.identifier();
                        let tabs = strip.tabs.borrow();
                        if let Some(pane) = tabs[index].panes.iter().find(|p| p.has(id)) {
                            *pane.title.borrow_mut() = title.to_string();
                            page_id = pane.page_id.get();
                        }
                    }
                    strip.notify();
                    if strip.index_of(browser) == Some(strip.active.get()) {
                        if let Some(window) = self.window.borrow().as_ref() {
                            let page = title.to_string();
                            let line = CefString::from(window_title(&page).as_str());
                            window.set_title(Some(&line));
                        }
                    }
                }
                // Every tab reports its title, not only the visible one: the index names every
                // page, and a background tab (restored, opened beside) was keeping whatever
                // placeholder title its first navigation carried -- usually the host name.
                report(browser, "/page_title", |body| {
                    body.insert("title".into(), json!(title.to_string()));
                    if page_id != 0 {
                        body.insert("page_id".into(), json!(page_id));
                    }
                });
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
            let url = crate::ipc::userfree_to_string(&frame.url());
            // A real navigation means the pane is no longer showing an error page; keep no stale
            // retry target. The error document is itself loaded as a `data:` page and must not clear it.
            if !url.starts_with("data:text/html") {
                clear_failed_url(&browser);
            }
            // `skiff://` pages are skiff itself — the console and the rail. They are not pages a reader
            // went to, and writing them into the store would put our own chrome in the archive. Our
            // `data:text/html` error document is the same kind of transient: reporting it as
            // `/page_open` minted a fake "ERR_…" page row and moved the pane's page_id onto it, so a
            // later `f` had no failed URL to retry and only reloaded the error document itself.
            if url.starts_with("skiff://") || url.starts_with("data:text/html") {
                return;
            }
            // A load this process was told to make for a row (`/reopen`, restore, or a navigation of a
            // pane that already has a row): name the row by id so the store updates that row rather
            // than looking a page up by url/target and minting a duplicate. A genuinely new tab has
            // page_id 0 and the answer supplies the new id.
            let known_page = strip_of(&browser)
                .and_then(|strip| {
                    let id = browser.identifier();
                    let tabs = strip.tabs.borrow();
                    tabs.iter()
                        .flat_map(|tab| tab.panes.iter())
                        .find(|pane| pane.has(id))
                        .map(|pane| pane.page_id.get())
                })
                .unwrap_or(0);
            let answer = report(&browser, "/page_open", |body| {
                body.insert("url".into(), json!(url));
                if known_page != 0 {
                    body.insert("page_id".into(), json!(known_page));
                }
            });
            // What this browser is showing, remembered where the inventory report reads it: the daemon
            // names a page by its row, so a window that cannot repeat that id cannot be routed to.
            if let Some(page_id) = opened_page(&answer)
                && let Some(strip) = strip_of(&browser)
                && let Some(index) = strip.index_of(&browser)
            {
                let id = browser.identifier();
                let showing = {
                    let tabs = strip.tabs.borrow();
                    index == strip.active.get()
                        && tabs.get(index).is_some_and(|tab| tab.pane().has(id))
                };
                {
                    let tabs = strip.tabs.borrow();
                    if let Some(pane) = tabs[index].panes.iter().find(|p| p.has(id)) {
                        pane.page_id.set(page_id);
                    }
                }
                // The page is part of the session from here on, whether or not the window it is in
                // survives the session: the daemon writes the set down, and a closed row does not end it.
                hold_page(page_id, &url, "");
                strip.publish();
                // A page arriving in the visible pane is what the reader is looking at — unless its
                // window is behind another one in this process.
                if showing && (strip.focused.get() || live_windows() <= 1) {
                    set_active_page(page_id);
                }
            }
        }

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
            let url = crate::ipc::userfree_to_string(&frame.url());
            // The filter box is not the console's default focus: a fresh load lands on the
            // document, just as a tab switch clears an inherited field focus.
            if url.starts_with(CONSOLE) {
                let code = CefString::from(CONSOLE_BLUR);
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

/// Remove a browser's pane (or whole tab) from its strip and show the neighbour.
///
/// Split out of `on_before_close` because a tab close is initiated by `do_close` (return 1, detach the
/// view, complete the teardown) while a window close reaches `on_before_close` with the tab still there.
fn remove_tab(strip: &Rc<Strip>, id: i32) -> Option<u64> {
    let mut tabs = strip.tabs.borrow_mut();
    let index = tabs.iter().position(|tab| tab.holds(id))?;
    if tabs[index].panes.len() > 1 {
        let pane = tabs[index].panes.iter().position(|p| p.has(id))?;
        let gone = tabs[index].panes[pane].page_id.get();
        let removed = tabs[index].panes.remove(pane);
        let last = tabs[index].panes.len().saturating_sub(1);
        tabs[index].focused.set(tabs[index].focused.get().min(last));
        let now = tabs[index].pane().page_id.get();
        let on_active_tab = index == strip.active.get();
        drop(tabs);
        drop(removed);
        forget_recent(gone);
        if active_page_is(gone) {
            // The mark can belong to a tab that is not `strip.active`: the reader can be on the
            // console while the page they came from is the active page. Closing that page must clear
            // the mark wherever the console is.
            set_active_page(if on_active_tab { now } else { 0 });
        }
        strip.layout();
        strip.notify();
        strip.publish();
        return Some(gone);
    }
    let gone = tabs[index].pane().page_id.get();
    let removed = tabs.remove(index);
    let next = next_tab_index(strip.active.get(), index, tabs.len());
    let remaining = tabs.len();
    let window = strip.window.borrow().is_some();
    strip.active.set(next);
    drop(tabs);
    // Dropping the Tab drops its BrowserView; CEF may call back into the strip synchronously, so
    // the RefCell borrow must be gone first.
    drop(removed);
    forget_recent(gone);
    if active_page_is(gone) {
        set_active_page(0);
    }
    if remaining > 0 && window {
        strip.show(next);
    }
    strip.publish();
    Some(gone)
}

/// Bring `strip`'s console/index tab forward. False when this strip has no console (a swarm window).
fn show_console_tab(strip: &Rc<Strip>) -> bool {
    let pos = {
        let tabs = strip.tabs.borrow();
        tabs.iter().position(|tab| tab.url().starts_with(CONSOLE))
    };
    let Some(index) = pos else { return false };
    strip.show(index);
    strip.publish();
    true
}

// Open the swarm window a page is being moved to, deferred because a window cannot be created from
// inside the old browser's DoClose callback.
wrap_task! {
    struct OpenSwarm {
        url: String,
        page_id: u64,
    }

    impl Task {
        fn execute(&self) {
            open_window_for(&self.url, Some(self.page_id));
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
                    let unread = strip
                        .tabs
                        .borrow()
                        .iter()
                        .flat_map(|tab| tab.panes.iter())
                        .find(|pane| pane.has(id))
                        .is_some_and(|pane| pane.close_unread.get());
                    let view = strip
                        .tabs
                        .borrow()
                        .iter()
                        .flat_map(|tab| tab.panes.iter())
                        .find(|pane| pane.has(id))
                        .map(|pane| View::from(&pane.view));
                    if let Some(mut view) = view
                        && let Some(window) = strip.window.borrow().as_ref()
                    {
                        window.remove_child_view(Some(&mut view));
                    }
                    let page_id = remove_tab(&strip, id).unwrap_or(0);
                    // A page being moved to a swarm window is not a close: its row stays live and
                    // the session keeps it; the old browser is just being replaced and do_close opens
                    // the new window once the tab is gone.
                    let moved_url = if page_id != 0 {
                        MOVING.with(|m| {
                            let mut list = m.borrow_mut();
                            let at = list.iter().position(|(id, _)| *id == page_id)?;
                            Some(list.remove(at).1)
                        })
                    } else {
                        None
                    };
                    if let Some(url) = moved_url {
                        let mut task = OpenSwarm::new(url, page_id);
                        post_delayed_task(ThreadId::UI, Some(&mut task), 0);
                    } else {
                        // A page the reader closed while the window stayed is a page the session no
                        // longer holds: `z` says "done with this one". The last tab (a swarm window)
                        // takes the window with it — close it on the next UI turn, after CEF has
                        // finished this close callback, and keep the row in the session.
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
                                // unread and returns to the index.
                                body.insert("mark_read".into(), json!(!unread));
                                if unread {
                                    body.insert("mark_unread".into(), json!(true));
                                }
                            }
                        });
                        if unread {
                            // Capital Z is "close this page and go back to the index": show this
                            // window's console, or for a closing swarm window raise the console of
                            // another window when one exists.
                            if !show_console_tab(&strip) {
                                let strips = STRIPS.with(|s| s.borrow().clone());
                                for other in strips {
                                    if Rc::ptr_eq(&other, &strip) {
                                        continue;
                                    }
                                    if show_console_tab(&other) {
                                        if let Some(window) =
                                            other.window.borrow().as_ref().map(retain)
                                        {
                                            window.bring_to_top();
                                            window.activate();
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let mut page_id = 0u64;
            if let Some(strip) = strip_of(&browser) {
                let id = browser.identifier();
                let tabs = strip.tabs.borrow();
                if let Some(pane) = tabs.iter().flat_map(|t| t.panes.iter()).find(|p| p.has(id)) {
                    page_id = pane.page_id.get();
                }
            }
            report(&browser, "/page_close", |body| {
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
            if let Some(strip) = strip_of(&browser) {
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
            _browser: Option<&mut cef::Browser>,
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
    }

    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(crate::app::request_handler())
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(Keys::new())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Chrome::new(self.window.clone()))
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
            crate::ipc::received(frame, message)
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
        // Created without taking focus (`hintSwarmBg`): show it, then hand activation back.
        background: Cell<bool>,
        // The window that held focus before this background one was created.
        restore: RefCell<Option<Window>>,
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

        // Frameless. The compositor still gets a real window (ADR-0003 needs one to tile it).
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
                let line = CefString::from(window_title("").as_str());
                window.set_title(Some(&line));
            }
            if let Some(window) = window.as_ref() {
                *self.strip.window.borrow_mut() = Some(retain(window));
            }
            let Some(window) = window else { return };
            // The same argument as the browser surface: the window is paper until the page paints.
            window.set_background_color(0xFFFF_FFFF);
            // Every tab is a child of the window; the box layout sizes the visible ones. The
            // rail is not a child at all: it is drawn by the visible page (`rail.js`), because CEF Views
            // has no paint hook and a page is the only surface skiff owns.
            for tab in self.strip.tabs.borrow().iter() {
                for pane in &tab.panes {
                    let mut child = View::from(&pane.view);
                    child.set_visible(0);
                    window.add_child_view(Some(&mut child));
                }
            }
            window.show();
            self.strip.show(self.strip.active.get());
            if self.background.get() {
                // Show() can activate the new window; hand focus back to the window the reader was
                // in. Background means loaded and placed, never raised or focused.
                self.strip.focused.set(false);
                window.deactivate();
                if let Some(window) = self.restore.borrow().as_ref().map(retain) {
                    window.activate();
                }
            } else {
                // A window is created in front: CEF's activation callback confirms it, and this keeps
                // the load that is about to land from being refused the active mark before that callback.
                self.strip.focused.set(true);
            }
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

        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _bounds: Option<&Rect>) {
            // CEF re-lays out its children on resize, and its layout makes one child fill the window:
            // a tiled tab has to say where its panes are again.
            self.strip.layout();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            // The page this window was showing is gone with it; if the index marked it, clear the mark.
            let showing = self.strip.visible_page();
            if active_page_is(showing) {
                set_active_page(0);
            }
            // Before the strip forgets itself: a registration that outlived its window would route
            // clicks at a window that is not there.
            self.strip.unregister();
            *self.strip.window.borrow_mut() = None;
            let strip = self.strip.clone();
            STRIPS.with(|strips| strips.borrow_mut().retain(|s| !Rc::ptr_eq(s, &strip)));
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
            // it a secure context; LOCAL marks it as served by this process; FETCH_ENABLED lets the page
            // fetch its own assets with CORS rules instead of the opaque scheme default.
            let options = SchemeOptions::STANDARD.get_raw()
                | SchemeOptions::SECURE.get_raw()
                | SchemeOptions::LOCAL.get_raw()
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

/// One window showing `target`. Called on CEF's UI thread, which is where a browser may be created.
///
/// Returns whether CEF made the window. `window_create_top_level` runs the delegate's
/// `on_window_created` before it returns, so the strip's own window slot answers the question: `false`
/// means there is nothing on screen, which the caller that promised a window must report instead of
/// returning as if it had opened one.
///
/// This is a **swarm** window: one page, one window, no console (ADR-0003/0006). The nest shape is
/// [`open_window_with`] with `console`: its strip always carries the index as its first tab.
pub fn open_window(target: &str) -> bool {
    open_window_with(&[(target.to_string(), None)], false, false)
}

/// One window holding `targets` as tabs, in order; the first is the one on screen.
///
/// A strip is filled *before* it is handed to `window_create_top_level`: the delegate's
/// `on_window_created` adds every pane it finds, so a window is never shown with fewer tabs than it was
/// asked for, and a restored session arrives as one window rather than as a flicker of one-tab windows.
///
/// `console` says which shape this is. A nest window gets the console as tab 0 and keeps it for
/// the window's whole life — there is no window without an index in it, not even one with no pages
/// (ADR-0006) — so the visible tab is the first target, or the console when there is none. A swarm
/// window gets exactly what it was asked for and no index at all.
fn open_window_with(targets: &[(String, Option<u64>)], console: bool, background: bool) -> bool {
    // Capture who had focus before adding a background window so the new window can hand it back.
    let previous = if background {
        STRIPS.with(|strips| {
            strips
                .borrow()
                .iter()
                .find(|s| s.focused.get())
                .and_then(|s| s.window.borrow().as_ref().map(retain))
        })
    } else {
        None
    };
    let strip = Rc::new(Strip {
        window: Rc::new(RefCell::new(None)),
        tabs: RefCell::new(Vec::new()),
        active: Cell::new(0),
        focused: Cell::new(false),
        registration: RefCell::new(None),
    });
    STRIPS.with(|strips| strips.borrow_mut().push(strip.clone()));
    if console {
        strip.open(CONSOLE, targets.is_empty(), 0);
    }
    for (index, (url, page_id)) in targets.iter().enumerate() {
        // A restored tab or a reopened row names the row it was opened for, so the pane carries the
        // id from its first load; the store revives that row instead of archiving the same url again.
        strip.open(url, index == 0, page_id.unwrap_or(0));
    }
    if targets.is_empty() && !console {
        strip.open(CONSOLE, true, 0);
    }
    let mut window_delegate = SkiffWindow::new(
        Rc::clone(&strip),
        Cell::new(false),
        Cell::new(background),
        RefCell::new(previous),
    );
    window_create_top_level(Some(&mut window_delegate));
    let made = strip.window.borrow().is_some();
    if !made {
        // A strip nobody holds is a strip no keypress may find: forget it, so the next request starts
        // from the same state a fresh process would.
        STRIPS.with(|strips| strips.borrow_mut().retain(|s| !Rc::ptr_eq(s, &strip)));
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
struct Held {
    page: u64,
    url: String,
    title: String,
}

thread_local! {
    /// The pages this session holds, in the order they were opened.
    ///
    /// Not the store's open rows: a row stops being open when its tab does, and closing a window closes
    /// every row it held, so `/session` answered `{}` after every clean quit and the next start always
    /// fell back to the index (measured: open two pages, close the window, `/session` empty). The set of
    /// pages that were open is a fact about the **session**, not about a row's lifetime, so the process
    /// keeps it and the daemon — the store's only writer — writes down what it is told, in one state slot.
    ///
    /// A set derived from the strips would not do either: the strips are emptied by exactly the event
    /// worth remembering (a window closing tears its tabs down one at a time), so a derivation reported
    /// `{}` at the one moment it mattered. Hence a list of its own, moved by the two things a reader
    /// does: a page becoming a tab (with its row), and `z` closing that tab.
    static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

/// A tab was opened for row `page`: it is part of this session until the reader closes it.
///
/// `skiff://` and a load with no row (`about:blank`, an error page) never enter: the first is chrome, the
/// second names nothing the store could bring back.
fn hold_page(page: u64, url: &str, title: &str) {
    if page == 0 || !url.starts_with("http") {
        return;
    }
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        match held.iter_mut().find(|entry| entry.page == page) {
            Some(entry) => {
                entry.url = url.to_string();
                if !title.is_empty() {
                    entry.title = title.to_string();
                }
            }
            None => held.push(Held {
                page,
                url: url.to_string(),
                title: title.to_string(),
            }),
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
        let before = held.len();
        held.retain(|entry| entry.page != page);
        held.len() != before
    });
    if gone {
        publish_held();
    }
}

/// The tab holding `browser` is being closed by `z`: take its row out of the session.

/// Tell the daemon what this process holds. Nothing here touches the store: the daemon is the writer, and
/// it already has a socket open to every window (ADR-0002).
fn publish_held() {
    let pages: Vec<Value> = HELD.with(|held| {
        held.borrow()
            .iter()
            .map(|entry| json!({ "id": entry.page, "url": entry.url, "title": entry.title }))
            .collect()
    });
    let request = json!({ "verb": "/session_hold", "pages": pages }).to_string();
    let answer = crate::ipc::daemon(&request);
    crate::trace(&format!(
        "the session holds {} page(s) → {answer}",
        pages.len()
    ));
}

/// The pages the last session left open, as the daemon knows them: `(url, row id)`.
///
/// The store is the daemon's (ADR-0002), so this asks rather than reads: the answer is the store's open
/// rows merged with the set the last browser process held (the daemon keeps both, so a clean quit — which
/// closes every row — still restores what was on screen). Nothing is remembered here — a browser process
/// that restored from its own list would be a second copy of the store, and the copy is the thing that
/// goes stale.
///
/// An answer that cannot be read is no pages, which is the same outcome as an empty store: the index
/// page opens, and that is a browser nobody has to explain.
fn remembered() -> Vec<(String, Option<u64>)> {
    let answer = crate::ipc::daemon(r#"{"verb":"/session"}"#);
    let Ok(value) = serde_json::from_str::<Value>(&answer) else {
        return Vec::new();
    };
    value
        .get("pages")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let url = row.get("url")?.as_str()?.trim();
                    // The console and the rail are skiff itself, not pages a reader went to: the store
                    // never holds them, and a session that "restored" one would be restoring chrome.
                    if !(url.starts_with("http://") || url.starts_with("https://")) {
                        return None;
                    }
                    Some((url.to_string(), row.get("id").and_then(Value::as_u64)))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A browser process's first window when nobody named a page: the last session, or the index.
///
/// One window with the remembered tabs — the previous session was one window in every case this can
/// tell apart: the store records pages, not windows, so "a window per page" would be a guess, and a
/// guess that opens five windows is worse than a strip of five tabs.
fn restore() -> (bool, usize) {
    let targets = remembered();
    let made = open_window_with(&targets, true, false);
    crate::trace(&format!(
        "restored {} page(s) from the last session ({made})",
        targets.len()
    ));
    (made, targets.len())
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

/// Record which page the reader is looking at and tell every console page in this process.
///
/// The push is a plain global call the panel installs (`__skiff_set_active`): the panel is a tab in
/// the same process, one `execute_java_script` away, and its own surface is the only thing that needs
/// the answer live. A console page that has not loaded its script yet misses the call and reads
/// `/active_page` when it does.
///
/// Viewing is also the recency record: outside an `x`/`c` step the page moves to the head of
/// `RECENT`, which is what `/active_pages` and tab stepping read (see `mru_order`).
pub fn set_active_page(id: u64) {
    if id != 0 && !STEPPING.get() {
        RECENT.with(|recent| {
            let mut recent = recent.borrow_mut();
            recent.retain(|&r| r != id);
            recent.insert(0, id);
            recent.truncate(64);
        });
    }
    let changed = ACTIVE_PAGE.with(|active| {
        if active.get() == id {
            false
        } else {
            active.set(id);
            true
        }
    });
    if !changed {
        return;
    }
    let code = format!("window.__skiff_set_active && window.__skiff_set_active({id})");
    with_console_frame(&code);
}

/// Run one snippet of JavaScript in every console tab this process holds.
///
/// Every console page is a tab here, in this process's own strips — one browser process owns every
/// window — so a push is one call per console tab and needs no channel of its own.
fn with_console_frame(code: &str) {
    let code = CefString::from(code);
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            for tab in strip.tabs.borrow().iter() {
                if !tab.url().starts_with(CONSOLE) {
                    continue;
                }
                for pane in &tab.panes {
                    if let Some(frame) = pane.browser().and_then(|b| b.main_frame()) {
                        frame.execute_java_script(Some(&code), None, 0);
                    }
                }
            }
        }
    });
}

/// Run a snippet in every page of this process (every window, every tab, every pane).
fn all_panes(code: &str) {
    let code = CefString::from(code);
    STRIPS.with(|strips| {
        for strip in strips.borrow().iter() {
            for tab in strip.tabs.borrow().iter() {
                for pane in &tab.panes {
                    if let Some(frame) = pane.browser().and_then(|b| b.main_frame()) {
                        frame.execute_java_script(Some(&code), None, 0);
                    }
                }
            }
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
    all_panes(&script);
}

/// Show one transient message in every page's bottom-bar message slot (background capture events,
/// daemon notices). The page-side bar owns the timeout and the message-over-hover priority.
pub fn flash(text: &str) {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    let code = format!("window.__skiff_message && window.__skiff_message({quoted})");
    all_panes(&code);
}

/// A config frame from the daemon: every console page applies the new values, and every page's
/// chrome re-reads the numbers it draws (rail, scrollbar, hints, omnibar, keymap).
pub fn config_changed(config: Value) {
    set_keybindings(&config);
    let payload = config.to_string();
    let quoted = serde_json::to_string(&payload).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "window.__skiff_config && window.__skiff_config(JSON.parse({quoted})); {CHROME_POKE}"
    );
    all_panes(&script);
}

/// Whether `id` is the page currently carrying the active mark (`0` never does).
fn active_page_is(id: u64) -> bool {
    id != 0 && ACTIVE_PAGE.with(|active| active.get()) == id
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
                .flat_map(|tab| tab.panes.iter())
                .find(|pane| pane.has(id))
                .map(|pane| pane.page_id.get())
        })
        .unwrap_or(0);
    json!({ "ok": true, "page_id": page_id }).to_string()
}

/// `/active_page`: the page the reader is looking at (`0` = none yet), as this process knows it.
pub fn active_page() -> String {
    json!({ "ok": true, "page_id": ACTIVE_PAGE.with(|active| active.get()) }).to_string()
}

/// `/active_pages`: every open page in every window, most recently viewed first (MRU), with the
/// window mode it lives in (`nest` = a window holding the console, `swarm` = a page-only window).
/// Pages never viewed this run follow in strip order. The omnibar's `p` list shows this order, and
/// draws the square/corners marker from the mode — the same distinction the index's active-row mark
/// makes.
pub fn active_pages() -> String {
    let found: Vec<(u64, Value)> = STRIPS.with(|strips| {
        let mut out = Vec::new();
        for strip in strips.borrow().iter() {
            let tabs = strip.tabs.borrow();
            let mode = if tabs.iter().any(|tab| tab.url().starts_with(CONSOLE)) {
                "nest"
            } else {
                "swarm"
            };
            let active_tab = strip.active.get();
            for (ti, tab) in tabs.iter().enumerate() {
                for (pi, pane) in tab.panes.iter().enumerate() {
                    let id = pane.page_id.get();
                    if id == 0 {
                        continue;
                    }
                    out.push((
                        id,
                        json!({
                            "page_id": id,
                            "title": pane.title.borrow().clone(),
                            "url": pane.url.clone(),
                            "mode": mode,
                            "active": ti == active_tab && pi == tab.focused.get(),
                        }),
                    ));
                }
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
static EXEC_PENDING: OnceLock<Mutex<std::collections::HashMap<u64, std::sync::mpsc::Sender<Value>>>> =
    OnceLock::new();

fn exec_pending() -> &'static Mutex<std::collections::HashMap<u64, std::sync::mpsc::Sender<Value>>> {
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
                for pane in tab.panes.iter() {
                    if pane.has(browser_id)
                        && let Some(frame) = pane.browser().and_then(|b| b.main_frame())
                    {
                        return Some(frame);
                    }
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
        let id = ACTIVE_PAGE.with(|active| active.get());
        (id != 0).then_some(id)
    });
    STRIPS.with(|strips| {
        let strips = strips.borrow();
        if let Some(id) = wanted {
            for strip in strips.iter() {
                let tabs = strip.tabs.borrow();
                for tab in tabs.iter() {
                    for pane in tab.panes.iter() {
                        if pane.page_id.get() == id
                            && let Some(frame) = pane.browser().and_then(|b| b.main_frame())
                        {
                            return Some(frame);
                        }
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
    script.push_str("); } catch (e) { __done({ ok: false, error: String((e && e.stack) || e) }); return; }\n");
    script.push_str("  Promise.resolve(__value).then(function (value) {\n");
    script.push_str("    var kind = \"json\", json;\n");
    script.push_str("    try {\n");
    script.push_str("      json = JSON.stringify(value);\n");
    script.push_str("      if (json === undefined) { kind = \"undefined\"; json = null; }\n");
    script.push_str("    } catch (e) {\n");
    script.push_str("      kind = \"string\";\n");
    script.push_str("      try { json = String(value); } catch (e2) { json = \"[unserializable]\"; }\n");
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
        Err(_) => json!({ "ok": false, "err": format!("exec_js timed out after {EXEC_TIMEOUT:?}") }),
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
/// The rail is a page, so this is an answer to a page; the geometry comes from the daemon's config
/// (the browser process holds no config of its own) and is passed through only when a key is set — the
/// rail has defaults for everything.
pub fn rail_state(browser: Option<&Browser>) -> String {
    let Some(strip) = browser.and_then(strip_of) else {
        return r#"{"ok":false,"err":"no strip"}"#.to_string();
    };
    let active = strip.active.get();
    let tabs: Vec<Value> = strip
        .tabs
        .borrow()
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            // A tab's colour is its first pane's; a tiled tab subdivides into one band per pane, each in
            // that pane's own colour, which is the same rule the console's surfaces follow (ADR-0006).
            let colour_of = |id: i32| {
                COLOURS
                    .with(|c| c.borrow().get(&id).cloned())
                    .unwrap_or_default()
            };
            let panes: Vec<Value> = tab
                .panes
                .iter()
                .enumerate()
                .map(|(pane_index, pane)| {
                    let id = pane.browser().map(|b| b.identifier()).unwrap_or(-1);
                    json!({
                        "index": pane_index,
                        "page_id": pane.page_id.get(),
                        "title": pane.title.borrow().clone(),
                        "colour": colour_of(id),
                        "active": index == active && pane_index == tab.focused.get(),
                    })
                })
                .collect();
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
                "panes": panes,
                "sections": sections,
                "view": view,
            })
        })
        .collect();
    let mut geometry = serde_json::Map::new();
    if let Ok(config) = serde_json::from_str::<Value>(&crate::ipc::daemon(r#"{"verb":"/config"}"#))
    {
        let keys = config.get("config");
        for (key, into) in [
            ("stripWidth", "width"),
            ("stripInset", "inset"),
            ("stripLength", "length"),
            ("stripCorner", "corner"),
            ("stripGradient", "gradient"),
            ("stripActive", "active"),
        ] {
            if let Some(value) = keys.and_then(|k| k.get(key)) {
                if !value.is_null() {
                    geometry.insert(into.to_string(), value.clone());
                }
            }
        }
    }
    json!({ "ok": true, "tabs": tabs, "geometry": geometry }).to_string()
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
        return json!({ "ok": true, "opened": true, "view": "page" }).to_string();
    };
    strip.show(index);
    let frame = strip.tabs.borrow()[index]
        .browser()
        .and_then(|b| b.main_frame());
    if let Some(frame) = frame {
        let literal = serde_json::Value::String(view.to_string()).to_string();
        let code = format!(
            "window.__skiff_set_view && window.__skiff_set_view({literal})"
        );
        frame.execute_java_script(Some(&CefString::from(code.as_str())), None, 0);
    }
    json!({ "ok": true, "view": view }).to_string()
}

/// The window's title line: the page's title, with the app's name in front.
///
/// Not decoration. A CEF window arrives on X11 with an empty WM_CLASS, so under niri it has no
/// `app_id`, and its `pid` is xwayland-satellite rather than this process -- neither field can answer
/// "is skiff already open". The title is the one handle both sides control, and "skiff -- <page>" is
/// also what a window list should read like.
pub fn window_title(page: &str) -> String {
    if page.trim().is_empty() || page == "untitled" {
        "skiff".to_string()
    } else {
        format!("skiff — {page}")
    }
}

/// A segment was clicked: show that tab.
pub fn rail_activate(browser: Option<&Browser>, index: u64, pane: Option<u64>) {
    if let Some(strip) = browser.and_then(strip_of) {
        strip.show(index as usize);
        if let Some(pane) = pane {
            strip.focus_pane(pane as usize);
        }
    }
}

/// What the panes are and where they sit, as CEF sees it.
///
/// The page can only report its own viewport, and a viewport lags a layout change; this reads the views,
/// which is what a tiling bug has to be diagnosed against.
pub fn tile_info(browser: Option<&Browser>) -> String {
    let Some(strip) = browser.and_then(strip_of) else {
        return r#"{"ok":false,"err":"no strip"}"#.to_string();
    };
    let window = strip.window.borrow().as_ref().map(|w| {
        let b = w.bounds();
        json!({ "width": b.width, "height": b.height })
    });
    let tabs: Vec<Value> = strip
        .tabs
        .borrow()
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let panes: Vec<Value> = tab
                .panes
                .iter()
                .map(|pane| {
                    let view = View::from(&pane.view);
                    let b = view.bounds();
                    json!({
                        "url": pane.url,
                        "title": pane.title.borrow().clone(),
                        "x": b.x,
                        "y": b.y,
                        "width": b.width,
                        "height": b.height,
                        "visible": view.is_visible(),
                    })
                })
                .collect();
            json!({ "index": index, "focused": tab.focused.get(), "panes": panes })
        })
        .collect();
    json!({ "ok": true, "window": window, "tabs": tabs }).to_string()
}

/// Open `url` in a new pane of the window's active tab (a hint taken with the tile key).
pub fn tile_at(browser: Option<&Browser>, url: &str) {
    match browser.and_then(strip_of) {
        Some(strip) => {
            strip.tile(url);
        }
        // A page outside any strip is a lone window; it has no tab to split, so this becomes a window.
        None => {
            open_window(url);
        }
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

/// The chrome's numbers moved — a config write, the only thing that can move them: every tab re-reads
/// what it was drawn from, hidden ones included, because a hidden tab is one switch away from being the
/// tab you are looking at and must already be right when it arrives.
pub fn chrome_changed() {
    all_panes(CHROME_POKE);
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
        assert!(editable(9001), "the focused console tab reports itself editable");
        assert!(!editable(9002), "a page in another tab keeps its keys");
        set_editable(9001, false);
        set_session_open(9003, true);
        assert!(session_open(9003));
        assert!(!session_open(9004));
        set_session_open(9003, false);
    }

    #[test]
    fn error_page_round_trips_the_failed_url() {
        let url = "https://mp.weixin.qq.com/s/ScXyvJxZ7ZoaTYToj4H5DA?a=1&b=2";
        let page = error_page(url, "ERR_CONNECTION_CLOSED", Errorcode::CONNECTION_CLOSED);
        assert_eq!(error_page_failed_url(&page).as_deref(), Some(url));
        assert_eq!(error_page_failed_url("https://example.com/"), None);
        assert_eq!(error_page_failed_url("data:text/html;charset=utf-8,%3Chtml%3E"), None);
    }
}
