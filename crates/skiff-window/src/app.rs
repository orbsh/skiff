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

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use cef::*;
use serde_json::{Value, json};

use crate::panel;

/// Set once by `run`: the URL the first window opens.
static URL: OnceLock<String> = OnceLock::new();

/// Key flags as CEF defines them (`cef_event_flags_t`); the binding exposes no enum for these.
const SHIFT_DOWN: u32 = 1 << 1;
const ALT_DOWN: u32 = 1 << 3;

/// Windows alive in this process. The last one closing ends the message loop.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// A page session is open (hints up, or the omnibar focused): the keys skiff would otherwise take
/// (`s`, `d`, `e`) belong to the page until the page says the session ended. Cleared by `/session_done`,
/// by a load, or by the next session.
static SESSION_OPEN: AtomicBool = AtomicBool::new(false);

/// The console's address. It is a page like any other, so it is also an ordinary tab.
pub const CONSOLE: &str = "skiff://panel/";

/// Every window's own handle, shared between its client (title) and its delegate (creation/destruction).
type WindowSlot = Rc<RefCell<Option<Window>>>;

thread_local! {
    /// Every strip in this process. A keypress arrives with a browser, and the browser finds its strip
    /// here — which is also how `Alt+q` knows which window to put the console in.
    static STRIPS: RefCell<Vec<Rc<Strip>>> = const { RefCell::new(Vec::new()) };

    /// The colour each page says it is, by browser id. The rail reads it; the page writes it (the
    /// browser process cannot see pixels, so the page is the only thing that can look at itself).
    static COLOURS: RefCell<std::collections::HashMap<i32, String>> =
        RefCell::new(std::collections::HashMap::new());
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
}

impl Pane {
    fn new(view: BrowserView, url: &str) -> Self {
        Pane {
            view,
            url: url.to_string(),
            title: RefCell::new(String::new()),
        }
    }

    fn browser(&self) -> Option<Browser> {
        self.view.browser()
    }

    fn has(&self, id: i32) -> bool {
        self.browser().map(|b| b.identifier()) == Some(id)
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
    fn new(view: BrowserView, url: &str) -> Self {
        Tab {
            panes: vec![Pane::new(view, url)],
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
}

impl Strip {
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
        self.layout();
        if let Some(browser) = self.tabs.borrow()[index].browser() {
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
        self.notify();
    }

    /// Split the active tab: `url` becomes a second (third, …) pane beside the current one, and takes
    /// the keys. Tiling is per tab, not per window, which is what makes "one tab, several pages" a tab.
    fn tile(&self, url: &str) -> Option<usize> {
        let index = self.active.get();
        let view = make_view(&self.window, url)?;
        if let Some(window) = self.window.borrow().as_ref() {
            let mut child = View::from(&view);
            window.add_child_view(Some(&mut child));
            child.set_visible(0);
        }
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.get_mut(index)?;
        tab.panes.push(Pane::new(view, url));
        let added = tab.panes.len() - 1;
        tab.focused.set(added);
        drop(tabs);
        self.show(index);
        Some(added)
    }

    /// Poke the rail, which then asks `/rail_state`: the rail knows how to draw, the browser knows what
    /// there is to draw. Only the visible tab needs poking — a hidden page's rail is not on screen.
    fn notify(&self) {
        let index = self.active.get();
        let frame = self
            .tabs
            .borrow()
            .get(index)
            .and_then(|tab| tab.browser())
            .and_then(|browser| browser.main_frame());
        if let Some(frame) = frame {
            let code = CefString::from("window.__skiff_rail_poke && window.__skiff_rail_poke()");
            frame.execute_java_script(Some(&code), None, 0);
        }
    }

    /// A new tab, added to the window if the window exists yet. Returns its index.
    fn open(&self, url: &str, foreground: bool) -> Option<usize> {
        let view = make_view(&self.window, url)?;
        if let Some(window) = self.window.borrow().as_ref() {
            let mut child = View::from(&view);
            window.add_child_view(Some(&mut child));
            child.set_visible(0);
        }
        let mut tabs = self.tabs.borrow_mut();
        tabs.push(Tab::new(view, url));
        let index = tabs.len() - 1;
        drop(tabs);
        if foreground {
            self.show(index);
        } else {
            self.notify();
        }
        Some(index)
    }

    /// The console's tab, made if this strip has none. `Alt+q` is the reason it exists as a function:
    /// the console is not a special window, so finding it is a tab lookup.
    fn console(&self) {
        if let Some(index) = self
            .tabs
            .borrow()
            .iter()
            .position(|t| t.url().starts_with(CONSOLE))
        {
            self.show(index);
        } else {
            self.open(CONSOLE, true);
        }
    }

    /// Step through the strip, wrapping. Direction is `+1` (next) or `-1` (previous).
    fn step(&self, by: isize) {
        let len = self.tabs.borrow().len();
        if len < 2 {
            return;
        }
        let now = self.active.get() as isize;
        let next = (now + by).rem_euclid(len as isize) as usize;
        self.show(next);
    }

    fn count(&self) -> usize {
        self.tabs.borrow().len()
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

fn paper() -> BrowserSettings {
    let mut settings = BrowserSettings::default();
    settings.background_color = 0xFFFF_FFFF;
    settings
}

/// A browser view for `url`, owned by nothing yet: the caller adds it to a window or to a strip.
fn make_view(window: &WindowSlot, url: &str) -> Option<BrowserView> {
    let mut client = SkiffClient::new(window.clone());
    let target = CefString::from(url);
    let settings = paper();
    let mut view_delegate = SkiffBrowserView::new();
    browser_view_create(
        Some(&mut client),
        Some(&target),
        Some(&settings),
        None,
        None,
        Some(&mut view_delegate),
    )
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
            // Ctrl and Meta stay the page's (and the compositor's); Alt is ours because the strip needs
            // keys that no page can claim.
            if event.modifiers & !(ALT_DOWN | SHIFT_DOWN) != 0 {
                return 0;
            }
            // While hints are up, their labels are the page's to read: `s`, `d` and `e` would otherwise
            // never reach the listener that is choosing a link.
            if SESSION_OPEN.load(Ordering::Relaxed) {
                return 0;
            }
            let Some(action) = shortcut(event.character as u8, alt) else {
                return 0;
            };
            let hit = match action {
                Action::Console => console(browser),
                Action::StepTab(by) => step_tab(browser, by),
                Action::Session(call) => session(browser, call),
                Action::Close => close(browser),
                Action::Scroll(by) => scroll(browser, by),
            };
            i32::from(hit)
        }
    }
}

/// What a keypress asks for, before anything has a browser to ask it of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Console,
    StepTab(isize),
    Session(&'static str),
    Close,
    Scroll(i32),
}

/// The key table (ADR-0006). Pure on purpose: the interesting part is *which* key does what, and that
/// is worth a test that needs no window.
///
/// Two families, three destinations. `s` follows a link you can see, `o` opens one you can name. Shift
/// puts it in a new tab of this window, Alt in a window of its own — which is what makes swarm mode a
/// modifier rather than a mode switch. `Alt+q` is the index page: a tab like any other, since the
/// console is also just a page (ADR-0006).
pub fn shortcut(key: u8, alt: bool) -> Option<Action> {
    Some(match (key, alt) {
        (b'q', true) => Action::Console,
        (b'k', true) => Action::StepTab(1),
        (b'j', true) => Action::StepTab(-1),
        (b'S', _) => Action::Session(session::HINT_TAB),
        (b's', true) => Action::Session(session::HINT_WINDOW),
        (b'O', _) => Action::Session(session::OMNIBAR_TAB),
        (b'o', true) => Action::Session(session::OMNIBAR_WINDOW),
        // `t` (tile beside this page) is deliberately unbound: the pane split is wired but the geometry
        // is not (ADR-0009), and a key that opens a page nobody can see is worse than a key that does
        // nothing.
        (b's', false) => Action::Session(session::HINT),
        (b'o', false) => Action::Session(session::OMNIBAR),
        (b'z', false) => Action::Close,
        (b'e', false) => Action::Scroll(-SCROLL),
        (b'd', false) => Action::Scroll(SCROLL),
        _ => return None,
    })
}

/// The three places a page session can send what it found, plus the two in-place ones.
pub mod session {
    pub const HINT: &str = "window.__skiff_hint && window.__skiff_hint(\"here\")";
    pub const HINT_TAB: &str = "window.__skiff_hint && window.__skiff_hint(\"tab\")";
    pub const HINT_WINDOW: &str = "window.__skiff_hint && window.__skiff_hint(\"window\")";
    pub const OMNIBAR: &str = "window.__skiff_omnibar && window.__skiff_omnibar(\"open\")";
    pub const OMNIBAR_TAB: &str = "window.__skiff_omnibar && window.__skiff_omnibar(\"tab\")";
    pub const OMNIBAR_WINDOW: &str = "window.__skiff_omnibar && window.__skiff_omnibar(\"window\")";
}

/// Start a session in the page. The scripts are installed with the page's context (`ipc::HINTS`,
/// `ipc::OMNIBAR`), so this is one call — and until the page reports the session over, its keys are the
/// page's to read.
fn session(browser: Option<&mut Browser>, call: &str) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else {
        return false;
    };
    SESSION_OPEN.store(true, Ordering::Relaxed);
    frame.execute_java_script(Some(&CefString::from(call)), None, 0);
    true
}

fn console(browser: Option<&mut Browser>) -> bool {
    match browser.and_then(|b| strip_of(&b)) {
        Some(strip) => {
            strip.console();
            true
        }
        None => false,
    }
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
pub fn hint_done() {
    SESSION_OPEN.store(false, Ordering::Relaxed);
}

/// Tell the daemon about this browser's page. The target id is CEF's own browser identifier: unique
/// inside the process, stable for the life of the browser, and the only name a tab has here.
fn report(browser: &Browser, verb: &str, more: impl FnOnce(&mut serde_json::Map<String, Value>)) {
    let mut body = serde_json::Map::new();
    body.insert("verb".into(), json!(verb));
    body.insert(
        "target_id".into(),
        json!(format!("w{}", browser.identifier())),
    );
    more(&mut body);
    let _ = crate::ipc::tell(&Value::Object(body).to_string());
}

/// A window of its own: swarm mode. The page is alone in it, which is the mode's promise.
pub fn open_window_at(url: &str) {
    open_window(url);
}

/// A tab in the window this browser belongs to. Called from the page (a hint taken with `Shift`), so it
/// arrives knowing which browser asked.
pub fn open_tab_at(browser: Option<&Browser>, url: &str, foreground: bool) {
    match browser.and_then(strip_of) {
        Some(strip) => {
            strip.open(url, foreground);
        }
        // A page outside any strip is a lone window; it gains no tabs, so a tab request there is a
        // window request rather than nothing.
        None => open_window(url),
    }
}

/// The page shown when a load fails, as a `data:` URL so it needs no scheme handler yet.
fn error_page(failed: &str, text: &str, code: Errorcode) -> String {
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>{text}</title>\
         <body style=\"background:#101418;color:#e8eef6;font:16px sans-serif;padding:48px\">\
         <h1 style=\"font-size:28px;font-weight:600\">{text}</h1>\
         <p style=\"opacity:.75;word-break:break-all\">{failed}</p>\
         <p style=\"opacity:.5\">{code:?}</p>\
         <p style=\"opacity:.5;margin-top:32px\">z closes this page</p></body>",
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

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// One keypress worth of scrolling, in CSS pixels.
const SCROLL: i32 = 120;

/// `z`: close the tab you are looking at. The last tab closing closes the window, which is what makes
/// one key enough for both modes.
fn close(browser: Option<&mut Browser>) -> bool {
    let Some(browser) = browser else { return false };
    match strip_of(&browser) {
        Some(strip) => {
            let last = strip.count() <= 1;
            let closed = browser.host().map(|h| h.try_close_browser()).unwrap_or(0) != 0;
            if last && closed {
                if let Some(window) = strip.window.borrow().as_ref() {
                    window.close();
                }
            }
            closed
        }
        None => false,
    }
}

/// Scroll the main frame by `by` pixels. JavaScript rather than a synthesized key event: the page may
/// have its own scroll container, and `window.scrollBy` is the one call that means "what the user sees".
fn scroll(browser: Option<&mut Browser>, by: i32) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else {
        return false;
    };
    let code = CefString::from(format!("window.scrollBy(0, {by})").as_str());
    frame.execute_java_script(Some(&code), None, 0);
    true
}

wrap_display_handler! {
    struct Chrome {
        window: WindowSlot,
    }

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(title) = title else { return };
            // The window's title is the visible tab's title. A background tab announcing one must not
            // rename the window its neighbour is showing.
            if let Some(browser) = browser.as_ref() {
                if let Some(strip) = strip_of(browser) {
                    if let Some(index) = strip.index_of(browser) {
                        let id = browser.identifier();
                        let tabs = strip.tabs.borrow();
                        if let Some(pane) = tabs[index].panes.iter().find(|p| p.has(id)) {
                            *pane.title.borrow_mut() = title.to_string();
                        }
                    }
                    strip.notify();
                    if strip.index_of(browser) != Some(strip.active.get()) {
                        return;
                    }
                }
                if let Some(window) = self.window.borrow().as_ref() {
                    let page = title.to_string();
                    let line = CefString::from(window_title(&page).as_str());
                    window.set_title(Some(&line));
                }
                report(browser, "/page_title", |body| {
                    body.insert("title".into(), json!(title.to_string()));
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
            // A hint session cannot outlive the page it was drawn on.
            SESSION_OPEN.store(false, Ordering::Relaxed);
            // A page row is written when the page starts: a navigation in this window is a page
            // the console must be able to name, and the title arrives later (on_title_change).
            let (Some(browser), Some(frame)) = (browser, frame) else { return };
            if frame.is_main() != 1 {
                return;
            }
            let url = crate::ipc::userfree_to_string(&frame.url());
            // `skiff://` pages are skiff itself — the console and the rail. They are not pages a reader
            // went to, and writing them into the store would put our own chrome in the archive.
            if url.starts_with("skiff://") {
                return;
            }
            report(&browser, "/page_open", |body| {
                body.insert("url".into(), json!(url));
            });
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // mudra showed chromium's error page, which has no keyboard of its own. Here the error is
            // data, drawn in this window: the keyboard handler belongs to the window, not the page, so
            // `z` keeps working on a page that failed to load.
            let Some(frame) = frame else { return };
            let text = error_text.map(CefString::to_string).unwrap_or_default();
            let failed = failed_url.map(CefString::to_string).unwrap_or_default();
            println!("load error {error_code:?} {text} — {failed}");
            let page = CefString::from(error_page(&failed, &text, error_code).as_str());
            frame.load_url(Some(&page));
        }
    }
}

wrap_life_span_handler! {
    struct Life;

    impl LifeSpanHandler {
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            report(&browser, "/page_close", |_| {});
            // The tab leaves the strip here rather than in `close`: a page can also go away by
            // navigating to a download, or by the window being destroyed, and the strip has to agree
            // with what exists either way.
            if let Some(strip) = strip_of(&browser) {
                let id = browser.identifier();
                strip.notify();
                let mut tabs = strip.tabs.borrow_mut();
                if let Some(index) = tabs.iter().position(|tab| tab.holds(id)) {
                    if tabs[index].panes.len() > 1 {
                        // One pane of a tiled tab closed: the tab keeps the rest and re-divides.
                        let tab = &mut tabs[index];
                        if let Some(pane) = tab.panes.iter().position(|p| p.has(id)) {
                            tab.panes.remove(pane);
                            let last = tab.panes.len().saturating_sub(1);
                            tab.focused.set(tab.focused.get().min(last));
                        }
                        drop(tabs);
                        strip.layout();
                        strip.notify();
                        return;
                    }
                    tabs.remove(index);
                    let active = strip.active.get();
                    let next = if index <= active && active > 0 { active - 1 } else { active };
                    strip.active.set(next.min(tabs.len().saturating_sub(1)));
                }
            }
        }
    }
}

wrap_client! {
    struct SkiffClient {
        window: WindowSlot,
    }

    impl Client {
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
            Some(Life::new())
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
            if !self.registered.replace(true) {
                LIVE.fetch_add(1, Ordering::SeqCst);
            }
        }

        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _bounds: Option<&Rect>) {
            // CEF re-lays out its children on resize, and its layout makes one child fill the window:
            // a tiled tab has to say where its panes are again.
            self.strip.layout();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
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
            let url = URL.get().map(String::as_str).unwrap_or("about:blank").to_string();
            open_window(&url);
        }
    }
}

/// The App object handed to `execute_process` and `initialize`.
pub fn app() -> App {
    SkiffApp::new()
}

/// One window showing `target`. Called on CEF's UI thread, which is where a browser may be created.
pub fn open_window(target: &str) {
    let strip = Rc::new(Strip {
        window: Rc::new(RefCell::new(None)),
        tabs: RefCell::new(Vec::new()),
        active: Cell::new(0),
    });
    STRIPS.with(|strips| strips.borrow_mut().push(strip.clone()));
    strip.open(target, true);
    let mut window_delegate = SkiffWindow::new(strip, Cell::new(false));
    window_create_top_level(Some(&mut window_delegate));
}

pub fn set_url(url: &str) {
    let _ = URL.set(url.to_string());
}

// ================= the rail's two verbs, and the page's colour =================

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
            json!({
                "index": index,
                "title": tab.pane().title.borrow().clone(),
                "colour": colour,
                "active": index == active,
                "panes": panes,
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
        None => open_window(url),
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
