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
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::_XEvent>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let Some(event) = event else { return 0 };
            // RAWKEYDOWN is the pre-IME press. Swallowing CHAR as well would eat the key entirely.
            if event.type_ != KeyEventType::RAWKEYDOWN || event.modifiers != 0 {
                return 0;
            }
            match event.character as u8 {
                b'z' | b'e' | b'd' => {
                    println!("key: {}", event.character as u8 as char);
                    1 // handled: the page never sees it
                }
                _ => 0,
            }
        }
    }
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
            _frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // mudra showed chromium's error page, which has no keyboard. Here the error is data;
            // drawing our own page is the next slice, so print it for now.
            let text = error_text.map(CefString::to_string).unwrap_or_default();
            let failed = failed_url.map(CefString::to_string).unwrap_or_default();
            println!("load error {error_code:?} {text} — {failed}");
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

// The window is built here, on the UI thread, once CEF is initialised — see the module docs for why a
// task rather than an `App`.
wrap_task! {
    struct OpenSkiff;

    impl Task {
        fn execute(&self) {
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
    }
}

/// Post the window onto CEF's UI thread. Must be called after `initialize` and before the message loop
/// runs, so the task executes on a live browser process.
pub fn open() {
    let mut task = OpenSkiff::new();
    cef::post_task(ThreadId::UI, Some(&mut task));
}

pub fn set_url(url: &str) {
    let _ = URL.set(url.to_string());
}
