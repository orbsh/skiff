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

use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};

use cef::*;

use crate::panel;

/// Set once by `run`, read on CEF's UI thread in `on_context_initialized`.
static URL: OnceLock<String> = OnceLock::new();

fn url() -> &'static str {
    URL.get().map(String::as_str).unwrap_or("about:blank")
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
    unsafe { cef::rc::Rc::add_ref(&*raw) };
    cef::rc::ConvertReturnValue::wrap_result(raw)
}

/// The one window this slice opens, reachable from handlers that CEF gives only a `Browser`.
///
/// `DisplayHandler::on_title_change` is the case that forces it: the title arrives addressed to the
/// browser, while `set_title` lives on the window, and CEF exposes no "window for this browser view"
/// lookup. Cleared in `on_window_destroyed` so a late title cannot touch a dead window.
static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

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
            if event.type_ != KeyEventType::RAWKEYDOWN || event.modifiers != 0 {
                return 0;
            }
            // Returns 1 for keys skiff owns: the page never sees them.
            match event.character as u8 {
                b'z' => i32::from(close(browser)),
                b'e' => i32::from(scroll(browser, -SCROLL)),
                b'd' => i32::from(scroll(browser, SCROLL)),
                // The address bar has no UI yet; the key is claimed so muscle memory is trained once.
                b'a' => {
                    println!("a: address bar not built yet");
                    1
                }
                _ => 0,
            }
        }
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
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// One keypress worth of scrolling, in CSS pixels.
const SCROLL: i32 = 120;

fn close(browser: Option<&mut Browser>) -> bool {
    browser.and_then(|b| b.host()).map(|host| host.try_close_browser()).is_some()
}

/// Scroll the main frame by `by` pixels. JavaScript rather than a synthesized key event: the page may
/// have its own scroll container, and `window.scrollBy` is the one call that means "what the user sees".
fn scroll(browser: Option<&mut Browser>, by: i32) -> bool {
    let Some(frame) = browser.and_then(|b| b.main_frame()) else { return false };
    let code = CefString::from(format!("window.scrollBy(0, {by})").as_str());
    frame.execute_java_script(Some(&code), None, 0);
    true
}

wrap_display_handler! {
    struct Chrome;

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let (Some(title), Some(window)) = (title, WINDOW.lock().unwrap().as_ref()) {
                window.set_title(Some(title));
            }
        }

        // `on_status_message` stays unimplemented on purpose: a browser with nothing to say has no
        // status bar, which is the whole point of the frameless window (ADR-0001).
    }
}

wrap_load_handler! {
    struct Page;

    impl LoadHandler {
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
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            // One window for now: when its browser goes, the process has nothing left to do.
            quit_message_loop();
        }
    }
}

wrap_client! {
    struct SkiffClient;

    impl Client {
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(Keys::new())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Chrome::new())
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

    impl BrowserViewDelegate {}
}

wrap_window_delegate! {
    struct SkiffWindow {
        browser_view: RefCell<Option<BrowserView>>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1280, height: 900 }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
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
            if let Some(window) = window.as_ref() {
                *WINDOW.lock().unwrap() = Some(retain(window));
            }
            let browser_view = self.browser_view.borrow();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };
            let mut view = View::from(browser_view);
            window.add_child_view(Some(&mut view));
            window.show();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            *WINDOW.lock().unwrap() = None;
            *self.browser_view.borrow_mut() = None;
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            // The browser decides whether the window may go; without this the close is ignored and the
            // process looks hung.
            let browser_view = self.browser_view.borrow();
            match browser_view.as_ref().and_then(|view| view.browser()) {
                Some(browser) => browser.host().map(|h| h.try_close_browser()).unwrap_or(1),
                None => 1,
            }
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

            open_window();
        }
    }
}

/// The App object handed to `execute_process` and `initialize`.
pub fn app() -> App {
    SkiffApp::new()
}

fn open_window() {
    let mut client = SkiffClient::new();
    let url = CefString::from(url());
    let settings = BrowserSettings::default();

    let mut view_delegate = SkiffBrowserView::new();
    let browser_view = browser_view_create(
        Some(&mut client),
        Some(&url),
        Some(&settings),
        None,
        None,
        Some(&mut view_delegate),
    );

    let mut window_delegate = SkiffWindow::new(RefCell::new(browser_view));
    window_create_top_level(Some(&mut window_delegate));
}

pub fn set_url(url: &str) {
    let _ = URL.set(url.to_string());
}
