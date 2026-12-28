//! The console's channel to skiffd: in-process, one window, no socket.
//!
//! The panel needs to call verbs (`status`, `pages`, …) — and, later, subscribe to changes. The old
//! arrangement was two ports: a static server for the assets and a WebSocket for the verbs. The assets
//! now travel over `skiff://` (see `panel.rs`); this module is the other half, and it takes the shortest
//! path CEF offers without `libcef_dll_wrapper` (which Linux does not build, and which is where CEF's
//! `CefMessageRouter` lives — so `window.cefQuery` is not available to us at all).
//!
//! The path that *is* available is the raw one, and it needs both processes:
//!
//! ```text
//!   page JS ──__skiff_invoke(id, json)──▶ V8Handler (renderer)
//!                                           │ ProcessMessage "skiff" {id, json}
//!                                           ▼
//!                                     Client::on_process_message_received (browser)
//!                                           │ skiffd's verb dispatcher
//!                                           ▼
//!   page JS ◀──__skiff_resolve(id, obj)── frame.execute_java_script
//! ```
//!
//! Two things follow from doing it by hand. The call is **asynchronous by construction** (a process
//! message cannot answer its own sender), so the page's promise suspension lives in JS — `__skiff_request`
//! in the panel's `index.html` keeps the pending map and resolves it when `__skiff_resolve` arrives.
//! And the renderer needs a frame to send on while `V8Handler::execute` is handed no context: the frame
//! from `on_context_created` is kept in a thread local, which is one window's worth of state and says so.

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use cef::*;
use serde_json::json;

/// The process-message name. Renderers see only messages under this name.
pub const MESSAGE: &str = "skiff";

type Dispatcher = Box<dyn Fn(&str) -> String>;

type SharedDispatcher = Arc<dyn Fn(&str) -> String + Send + Sync>;

thread_local! {
    /// skiffd's verbs, installed before `initialize`. The dispatcher takes the request JSON and returns
    /// the answer JSON; it runs on CEF's UI thread, which is the thread that opened the store.
    static INVOKE: RefCell<Option<Dispatcher>> = const { RefCell::new(None) };
}

/// The hint script, compiled in. It is installed in every page context together with `__skiff_invoke`,
/// because the hints need that function to ask for a window and to report that the session ended.
pub const HINTS: &str = include_str!("hint.js");

/// The omnibar's command engine: registry, parser, async completion. Installed before `omnibar.js`.
pub const COMMANDLINE: &str = include_str!("commandline.js");

/// The omnibar, installed the same way and for the same reason.
pub const OMNIBAR: &str = include_str!("omnibar.js");

/// The page's guess at its own dominant colour, for the strip's segments.
pub const COLOUR: &str = include_str!("colour.js");

/// The strip itself, drawn by the page it belongs to.
pub const RAIL: &str = include_str!("rail.js");

/// The scrollbar's half of the gutter: same numbers as the rail, length proportional to the content.
pub const SCROLL: &str = include_str!("scroll.js");

/// The status bar's cluster of page controls: the shared Mark/RankFuse/Capsule widgets the console
/// uses too, in template-free DOM + a bundled Solid runtime (no wasm, no innerHTML templates).
pub const SOLID: &str = include_str!("solid.js");
/// Shared Solid widgets compiled from `crates/skiff-panel/ui/src/widgets.ts` by `ui/build.sh`.
pub const WIDGETS: &str = include_str!("../../skiff-panel/dist/skiff-widgets.js");
pub const STATUSUI: &str = include_str!("statusui.js");
pub const STATUSBAR: &str = include_str!("statusbar.js");

/// The little continuation menu a key prefix (`y`) shows while it waits for its second key.
pub const SEQUENCE: &str = include_str!("sequence.js");

/// `?`: the keymap overlay, drawn from `/keymap` so it shows the effective bindings.
pub const HELP: &str = include_str!("help.js");

/// The page as markdown: the DOM half of the export (ADR-0007 — text needs no rendering).
pub const MARKDOWN: &str = include_str!("markdown.js");

/// The page's half of `b`: ask `/fill_password` and type the answer into the login form.
pub const PASSWORDFILL: &str = include_str!("passwordfill.js");

/// The page's `/` find bar (the search itself runs in the browser via `CefBrowserHost::Find`).
pub const FIND: &str = include_str!("find.js");

/// Whether the focused element takes text. Reported, never asked: a pre-key event cannot wait for a
/// renderer, so the answer has to have arrived before the key does.
pub const EDITABLE: &str = include_str!("editable.js");

/// Delivery for every answer the page's verbs produce: one arrival, any number of listeners.
///
/// **Ids are allocated here, page-wide, and that is the channel's invariant.** An answer is matched to
/// its request by the id alone, and a page holds several consumers (the console, the rail, the gutter's
/// two numbers, the hints, the omnibar, the export) that all hear every arrival. A consumer that counts
/// from 1 of its own therefore hands its answer to whichever consumer asked first with the same number:
/// measured on `skiff://panel/`, the console's `/ctx_pages` was settled by the rail's `/rail_state`
/// (217 bytes of geometry instead of 132 rows) and the index drew an empty list while the daemon
/// answered every verb. `0` means "no answer wanted" — the fire-and-forget sends — so nothing ever
/// waits on it.
pub const CHANNEL: &str = r#"
(() => {
  if (window.__skiff_on_answer) return
  const listeners = []
  let ids = 0
  window.__skiff_on_answer = (listener) => { listeners.push(listener) }
  window.__skiff_id = () => ++ids
  window.__skiff_resolve = (id, payload) => {
    for (const listener of listeners) {
      try { listener(id, payload) } catch (e) { /* one consumer's bug is not another's */ }
    }
  }
  // A page's CSP may forbid inline <style> (style-src 'nonce-…' without unsafe-inline), which
  // drops every chrome style element on that page. A constructed stylesheet is CSSOM, not inline
  // style, so it still applies; pages without constructable stylesheets fall back to <style>.
  const sheets = new Map()
  window.__skiff_style = (id, css) => {
    if (typeof CSSStyleSheet === 'function' && 'adoptedStyleSheets' in document) {
      try {
        let sheet = sheets.get(id)
        if (sheet) {
          sheet.replaceSync(css)
        } else {
          sheet = new CSSStyleSheet()
          sheet.replaceSync(css)
          document.adoptedStyleSheets = document.adoptedStyleSheets.concat(sheet)
          sheets.set(id, sheet)
        }
        return
      } catch (e) {
        sheets.delete(id)
      }
    }
    let node = document.getElementById(id)
    if (!node) {
      node = document.createElement('style')
      node.id = id
      ;(document.head || document.documentElement).appendChild(node)
    }
    node.textContent = css
  }
})()
"#;

/// A collector renders a page nobody looks at: the hints, the omnibar, the rail and the scrollbar are
/// all chrome for a reader, so a collect run installs none of them.
///
/// The flag cannot be a process-static set by the browser process -- page scripts run in a *renderer*
/// child, which never sees that static. It rides on the browser's `extra_info` instead and is read in
/// `on_browser_created`, which is the renderer's own first callback. Keyed by browser id: a renderer
/// process can be reused across browsers (the collector and a visible tab may share one), and a bare
/// collector must not strip the chrome from the next visible page in that process.
static BARE: std::sync::Mutex<Option<std::collections::HashMap<i32, bool>>> =
    std::sync::Mutex::new(None);

/// The key a browser's `extra_info` carries when it wants a page with no chrome.
pub const BARE_KEY: &str = "bare";

/// Install the verb dispatcher. Called once, from the browser process, before CEF starts.
pub fn set_invoke(dispatcher: Box<dyn Fn(&str) -> String>) {
    INVOKE.with(|slot| *slot.borrow_mut() = Some(dispatcher));
}

/// A cloneable copy of the daemon dispatcher for slow asks (`/fill_password`): the browser process
/// handles those on a worker thread so neither CEF's UI thread nor the page's key flow waits 15 s,
/// and posts the answer back to the UI thread. The renderer-facing thread-local above is not
/// reachable from a worker thread.
static ASYNC_INVOKE: OnceLock<SharedDispatcher> = OnceLock::new();
static FAST_INVOKE: OnceLock<SharedDispatcher> = OnceLock::new();

pub fn set_async_invoke(dispatcher: Arc<dyn Fn(&str) -> String + Send + Sync>) {
    let _ = ASYNC_INVOKE.set(dispatcher);
}

/// The dispatcher for a daemon call made on a thread that must stay responsive (CEF's UI thread).
/// It uses a short socket budget so a slow or wedged daemon fails open instead of freezing the window.
pub fn set_fast_invoke(dispatcher: Arc<dyn Fn(&str) -> String + Send + Sync>) {
    let _ = FAST_INVOKE.set(dispatcher);
}

/// Verbs the browser process must answer itself: a page cannot make a window, and only the browser
/// knows when a page-key session (hints, the omnibar) is over. Everything else goes to skiffd's dispatcher.
///
/// `None` means "not mine" — the request carries on to `answer`.
pub(crate) fn browser_command(request: &str, browser: Option<&Browser>) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(request).ok()?;
    match value.get("verb")?.as_str()? {
        "/session_done" => {
            let browser_id = browser.map(|b| b.identifier()).unwrap_or(0);
            crate::app::hint_done(browser_id);
            Some(r#"{"ok":true}"#.to_string())
        }
        // A reader document saying its first content is painted. The collector settles its
        // off-screen capture on this instead of a fixed timer; a visible window has nothing to
        // settle, so the verb stays local and never reaches the daemon.
        "/reader_painted" => Some(r#"{"ok":true}"#.to_string()),
        // A script session (hint, omnibar, help) has actually put its UI on screen. The browser
        // watchdog clears the key claim if this never arrives, so a script that failed to inject
        // cannot leave the keyboard dead for the life of the page.
        "/session_ready" => {
            let browser_id = browser.map(|b| b.identifier()).unwrap_or(0);
            crate::app::session_ready(browser_id);
            Some(r#"{"ok":true}"#.to_string())
        }
        // A window of its own: a sidecar instance (main when none exists). A page already live
        // elsewhere is raised; `page_id` is the row the new window revives (a closed row was clicked).
        "/window_open" => {
            let url = value.get("url")?.as_str()?;
            let url = crate::app::resolve_url_if_local(url);
            let page_id = value.get("page_id").and_then(serde_json::Value::as_u64);
            let opener = browser.map(crate::app::opener_of).unwrap_or_default();
            crate::app::open_sidecar(&url, page_id, &opener);
            Some(r#"{"ok":true}"#.to_string())
        }
        // Local path resolution for typed input and the `read` command: the browser process knows
        // `$HOME` and its own cwd (ADR-0012).
        "/resolve_path" => {
            let raw = value.get("path").and_then(serde_json::Value::as_str)?;
            Some(crate::app::resolve_path_verb(raw))
        }
        // A hint/omnibar destination naming a window instance (`instance` 0 = main, N = sidecar N) and
        // whether the digit was explicit (a live row is moved rather than merely followed).
        "/open_in" => {
            let url = value
                .get("url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let url = crate::app::resolve_url_if_local(url);
            let instance = match value.get("instance").and_then(serde_json::Value::as_u64) {
                Some(n) => n as u32,
                // Omitted means the caller's own window: an index search row behaves like `s` there.
                None => browser
                    .and_then(crate::app::strip_of)
                    .map(|strip| strip.instance_number())
                    .unwrap_or(0),
            };
            let page_id = value.get("page_id").and_then(serde_json::Value::as_u64);
            let explicit = value
                .get("explicit")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            Some(crate::app::open_in(
                browser, instance, &url, page_id, explicit,
            ))
        }
        // The daemon's window inventory changed: push it to every console page (the square/corners
        // markers and the sidecar map draw from it).
        "/windows_changed" => {
            let windows = value
                .get("windows")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            crate::app::windows_changed(windows);
            Some(r#"{"ok":true}"#.to_string())
        }
        // The daemon's way of raising a page: `/focus_page` names the page and the target the window
        // itself reported, and the window answers what it did with them. A page that asks this is a bug
        // (a page cannot raise somebody else's tab), but the same dispatch serves both — that is what
        // keeps one verb one behaviour.
        "/focus_page" => {
            let target = value.get("target_id").and_then(serde_json::Value::as_str)?;
            let locator = value.get("locator").and_then(serde_json::Value::as_str);
            Some(crate::app::focus_target_with_locator(target, locator))
        }
        // A tab in the strip this page belongs to. `background` is the fourth destination ADR-0006
        // names: the page opens where you can see it, or it waits.
        "/tab_open" => {
            let url = value.get("url")?.as_str()?;
            let url = crate::app::resolve_url_if_local(url);
            let foreground =
                value.get("background").and_then(serde_json::Value::as_bool) != Some(true);
            let page_id = value.get("page_id").and_then(serde_json::Value::as_u64);
            if browser.is_some() {
                crate::app::open_tab_at(browser, &url, foreground, page_id);
            } else if let Some(window) = value.get("window").and_then(serde_json::Value::as_str) {
                // A daemon frame names the window the console lives in: an index click opens a tab
                // there rather than a new sidecar window.
                crate::app::open_tab_in_window(window, &url, page_id, foreground);
            } else {
                crate::app::open_tab_at(browser, &url, foreground, page_id);
            }
            Some(r#"{"ok":true}"#.to_string())
        }
        // The rail: a page in its own column, asking what to draw and telling what was clicked.
        "/rail_state" => Some(crate::app::rail_state(browser)),
        "/rail_activate" => {
            let index = value.get("index")?.as_u64()?;
            crate::app::rail_activate(browser, index);
            Some(r#"{"ok":true}"#.to_string())
        }
        // Whether the focused element takes text: `s`, `d`, `z` are the page's while one does. The
        // answer repeats what the window now holds, so a report can be seen to have landed.
        "/editable" => {
            let value = value.get("value")?.as_bool()?;
            let browser_id = browser.map(|b| b.identifier()).unwrap_or(0);
            Some(
                json!({ "ok": true, "editable": crate::app::set_editable(browser_id, value) })
                    .to_string(),
            )
        }
        // A page reporting the colour it thinks it is.
        "/page_color" => {
            let colour = value.get("colour")?.as_str()?;
            crate::app::page_colour(browser, colour);
            Some(r#"{"ok":true}"#.to_string())
        }
        // The console reporting what it can be: its surfaces and the current one. Published rather than
        // known here, because the console is the only thing that names its own surfaces — and published
        // rather than read off the page, because the rail is drawn in *every* tab.
        "/sections" => {
            let sections = value.get("sections")?.as_array()?.clone();
            let view = value
                .get("view")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            crate::app::set_sections(browser, sections, view);
            Some(r#"{"ok":true}"#.to_string())
        }
        // The omnibar's `q` command: close the page that asked (the same act as `z`).
        "/close_self" => Some(crate::app::close_self(browser)),
        // The index square: close the tab showing `page_id` (the console's `/close` row write also
        // sends this frame so the browser tab and its active mark go with the row).
        "/close_page" => {
            let page_id = value.get("page_id").and_then(serde_json::Value::as_u64)?;
            Some(crate::app::close_page_by_id(page_id))
        }
        // The omnibar's `console ` command: read the console's published surfaces and switch its view.
        "/console_sections" => Some(crate::app::console_sections(browser)),
        "/console_view" => {
            let view = value
                .get("view")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("index");
            Some(crate::app::console_view(browser, view))
        }
        // The page the reader is looking at in this window: the console asks once when its panel
        // loads, and gets later moves pushed through `__skiff_set_active`.
        "/active_page" => Some(crate::app::active_page(browser)),
        // Every open page across all windows, with its window mode; the omnibar's `p` list reads it.
        "/active_pages" => Some(crate::app::active_pages()),
        // Which store row this pane is showing; the page's status bar reads itself by this id.
        "/page_self" => Some(crate::app::page_self(browser)),
        // The rows a write burst moved, pushed down the window lease by the daemon.
        "/delta" => {
            let delta = value.get("delta")?.clone();
            crate::app::delta(delta);
            Some(r#"{"ok":true}"#.to_string())
        }
        // The daemon's ad-filter set changed: compile the new rules in place, no reload needed.
        "/adblock_changed" => {
            let rules: Vec<String> = value
                .get("rules")
                .and_then(serde_json::Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            crate::app::set_adblock_rules(rules);
            Some(r#"{"ok":true}"#.to_string())
        }
        // A setting write moved the config: the console pages apply the new values and every
        // page's chrome re-reads what it draws.
        "/config_changed" => {
            let config = value.get("config")?.clone();
            crate::app::config_changed(config);
            Some(r#"{"ok":true}"#.to_string())
        }
        // A transient notice from the daemon (background capture starting/saved, ...). Every page's
        // bottom bar shows it; the page-side bar owns the timeout and priority over hover hints.
        "/message" => {
            let text = value
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if !text.is_empty() {
                crate::app::flash(text);
            }
            Some(r#"{"ok":true}"#.to_string())
        }
        // The result of an `/exec_js` wrapper running in a page: hand it to the waiting caller in
        // this process; it never needs the daemon or the store.
        "/exec_js_result" => Some(crate::app::complete_exec_js(&value)),
        // A write moved the config, and the chrome is drawn from it: every tab re-reads its numbers.
        "/chrome_changed" => {
            crate::app::chrome_changed();
            Some(r#"{"ok":true}"#.to_string())
        }
        _ => None,
    }
}

/// Ask the browser process or the daemon, in that order — the same path a page's `__skiff_invoke`
/// takes. The browser itself uses it to report the pages it holds (`/page_open`, `/page_title`,
/// `/page_close`), so the store is written by the thing that knows.
pub fn tell(request: &str) -> String {
    match browser_command(request, None) {
        Some(answer) => answer,
        None => answer(request),
    }
}

/// The daemon's own verbs, for the browser side of the process. Synchronous callers run on CEF's UI
/// thread; use the short-budget dispatcher when one was installed so a wedged daemon cannot freeze
/// every window. Bulk page requests go through `ASYNC_INVOKE` on a worker instead.
pub fn daemon(request: &str) -> String {
    if let Some(fast) = FAST_INVOKE.get() {
        return fast(request);
    }
    answer(request)
}

fn answer(request: &str) -> String {
    match INVOKE.try_with(|slot| slot.borrow().as_ref().map(|f| f(request))) {
        Ok(Some(text)) => text,
        // A page that asks before the daemon installed its verbs is a bug in our startup order, and
        // saying so beats an empty string that parses as nothing.
        _ => r#"{"ok":false,"err":"no verb dispatcher"}"#.to_string(),
    }
}

/// A CEF string that owns its bytes and has no `Display` in this release.
#[allow(unsafe_code)]
pub fn userfree_to_string(value: &CefStringUserfreeUtf16) -> String {
    let raw: Option<&cef::sys::_cef_string_utf16_t> = value.into();
    let Some(raw) = raw else { return String::new() };
    if raw.str_.is_null() || raw.length == 0 {
        return String::new();
    }
    // SAFETY: `str_` points at `length` UTF-16 code units owned by `value`.
    let units = unsafe { std::slice::from_raw_parts(raw.str_, raw.length) };
    String::from_utf16_lossy(units)
}

/// A second owned reference to a CEF object handed to us as a borrow.
#[allow(unsafe_code)]
fn retain_frame(frame: &Frame) -> Frame {
    let raw = ImplFrame::get_raw(frame);
    // SAFETY: `raw` is live for at least the duration of the callback that handed it over.
    unsafe { cef::rc::Rc::add_ref(&*raw) };
    cef::rc::ConvertReturnValue::wrap_result(raw)
}

/// Wraps an answer as a JS string literal, so `JSON.parse(<lit>)` sees exactly the bytes we sent.
pub(crate) fn js_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

wrap_v8_handler! {
    struct Invoke {
        frame: Frame,
    }

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            exception: Option<&mut CefString>,
        ) -> i32 {
            let Some(arguments) = arguments else { return 0 };
            if arguments.len() < 2 {
                if let Some(exception) = exception {
                    *exception = CefString::from("__skiff_invoke(id, request) needs two arguments");
                }
                return 0;
            }
            let id = arguments[0].as_ref().map(|v| v.int_value()).unwrap_or_default();
            let request = arguments[1]
                .as_ref()
                .map(|v| userfree_to_string(&v.string_value()))
                .unwrap_or_default();

            let mut message = match process_message_create(Some(&CefString::from(MESSAGE))) {
                Some(message) => message,
                None => return 0,
            };
            if let Some(args) = message.argument_list() {
                args.set_int(0, id);
                args.set_string(1, Some(&CefString::from(request.as_str())));
            }
            // Send through the frame this function was installed in. A renderer can hold several frames
            // (a page and its iframes share the process), and each context builds its own handler; a
            // process-wide frame slot would let a later iframe steal the main frame's channel.
            self.frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            // 1 when the call was taken; the answer arrives later through `__skiff_resolve`.
            1
        }
    }
}

wrap_render_process_handler! {
    struct Renderer;

    impl RenderProcessHandler {
        fn on_browser_created(
            &self,
            browser: Option<&mut Browser>,
            extra_info: Option<&mut DictionaryValue>,
        ) {
            let id = browser.map(|b| b.identifier()).unwrap_or(0);
            let bare = extra_info
                .map(|info| {
                    let key = CefString::from(BARE_KEY);
                    info.has_key(Some(&key)) == 1 && info.int(Some(&key)) == 1
                })
                .unwrap_or(false);
            if let Ok(mut map) = BARE.lock() {
                map.get_or_insert_with(std::collections::HashMap::new)
                    .insert(id, bare);
            }
        }

        fn on_context_created(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let bare = browser
                .map(|b| b.identifier())
                .and_then(|id| BARE.lock().ok().and_then(|map| map.as_ref().and_then(|m| m.get(&id).copied())))
                .unwrap_or(false);
            let (Some(frame), Some(context)) = (frame, context) else { return };
            let frame_ref = retain_frame(frame);

            let Some(global) = context.global() else { return };
            let name = CefString::from("__skiff_invoke");
            let mut handler = Invoke::new(frame_ref);
            let Some(mut function) = v8_value_create_function(Some(&name), Some(&mut handler)) else {
                    return;
            };
            global.set_value_bykey(Some(&name), Some(&mut function), cef::sys::cef_v8_propertyattribute_t::V8_PROPERTY_ATTRIBUTE_NONE.into());
            if bare {
                return;
            }
            // The channel's delivery half, installed before any page script runs. It is a registry
            // rather than a single function because more than one consumer lives in a page: the
            // console parks its own promises, the rail parks its own, and whichever of them assigns
            // `window.__skiff_resolve` last would otherwise own every answer. A page that wants
            // answers registers with `__skiff_on_answer`.
            let prelude = CefString::from(CHANNEL);
            frame.execute_java_script(Some(&prelude), None, 0);
            // Before anything else that reads keys: a page whose first field is focused on load has to
            // have reported that by the time a key can arrive.
            let editable = CefString::from(EDITABLE);
            frame.execute_java_script(Some(&editable), None, 0);
            // Hints live with the page: installed once per context, not re-parsed on every keypress.
            let hints = CefString::from(HINTS);
            frame.execute_java_script(Some(&hints), None, 0);
            let commandline = CefString::from(COMMANDLINE);
            frame.execute_java_script(Some(&commandline), None, 0);
            let omnibar = CefString::from(OMNIBAR);
            frame.execute_java_script(Some(&omnibar), None, 0);
            let colour = CefString::from(COLOUR);
            frame.execute_java_script(Some(&colour), None, 0);
            let rail = CefString::from(RAIL);
            frame.execute_java_script(Some(&rail), None, 0);
            let scroll = CefString::from(SCROLL);
            frame.execute_java_script(Some(&scroll), None, 0);
            let solid = CefString::from(SOLID);
            frame.execute_java_script(Some(&solid), None, 0);
            let widgets = CefString::from(WIDGETS);
            frame.execute_java_script(Some(&widgets), None, 0);
            let statusui = CefString::from(STATUSUI);
            frame.execute_java_script(Some(&statusui), None, 0);
            let statusbar = CefString::from(STATUSBAR);
            frame.execute_java_script(Some(&statusbar), None, 0);
            let sequence = CefString::from(SEQUENCE);
            frame.execute_java_script(Some(&sequence), None, 0);
            let help = CefString::from(HELP);
            frame.execute_java_script(Some(&help), None, 0);
            let markdown = CefString::from(MARKDOWN);
            frame.execute_java_script(Some(&markdown), None, 0);
            let passwordfill = CefString::from(PASSWORDFILL);
            frame.execute_java_script(Some(&passwordfill), None, 0);
            let find = CefString::from(FIND);
            frame.execute_java_script(Some(&find), None, 0);
            // `__skiff_resolve` is the page's own function (index.html); if it is missing the answer is
            // simply dropped, which is what a page that opted out deserves.
        }

        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            let (Some(frame), Some(message)) = (frame, message) else { return 0 };
            if userfree_to_string(&message.name()) != MESSAGE {
                return 0;
            }
            let Some(args) = message.argument_list() else { return 1 };
            let id = args.int(0);
            let request = userfree_to_string(&args.string(1));
            let reply = answer(&request);
            let script = format!(
                "window.__skiff_resolve && window.__skiff_resolve({id}, JSON.parse({}))",
                js_literal(&reply)
            );
            frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
            1
        }
    }
}

/// The renderer half, handed to CEF through the `App`.
pub fn render_handler() -> RenderProcessHandler {
    Renderer::new()
}

/// The JSON request a page sent, if this process message is the page channel's. A caller that
/// wants to peek at a verb before the ordinary dispatch (the collector's `/reader_painted`) reads
/// it here without consuming anything: `received` re-reads the same message.
pub(crate) fn request_of(message: Option<&ProcessMessage>) -> Option<String> {
    let message = message?;
    if userfree_to_string(&message.name()) != MESSAGE {
        return None;
    }
    let args = message.argument_list()?;
    Some(userfree_to_string(&args.string(1)))
}

/// Run a page's answered request through the browser itself and return the reply script. The
/// `browser_command` verbs are local (window, session, delta, …) and run here; everything else is a
/// daemon request and must never be sent while CEF's UI thread is the caller — a wedged daemon would
/// freeze every window and shortcut for up to the client's call timeout. `received` keeps the
/// synchronous form for hidden collection windows (which have their own reply channel); the visible
/// Skiff browser uses [`received_async`] so the daemon round trip runs on a worker thread.
pub fn received(frame: Option<&mut Frame>, message: Option<&mut ProcessMessage>) -> i32 {
    let (Some(frame), Some(message)) = (frame, message) else {
        return 0;
    };
    if userfree_to_string(&message.name()) != MESSAGE {
        return 0;
    }
    let Some(args) = message.argument_list() else {
        return 1;
    };
    let id = args.int(0);
    let request = userfree_to_string(&args.string(1));
    let browser = frame.browser();
    // `/fill_password` may wait up to 15 s for a password manager; run the dispatcher on a worker
    // thread and resolve the page promise when it answers, instead of blocking CEF's UI thread.
    if serde_json::from_str::<serde_json::Value>(&request)
        .ok()
        .and_then(|value| {
            value
                .get("verb")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .as_deref()
        == Some("/fill_password")
        && let Some(dispatcher) = ASYNC_INVOKE.get()
        && let Some(browser) = browser.as_ref()
    {
        let browser_id = browser.identifier();
        let dispatcher = Arc::clone(dispatcher);
        let request = request.clone();
        std::thread::spawn(move || {
            let reply = dispatcher(&request);
            crate::app::post_resolve_call(browser_id, id, reply);
        });
        return 1;
    }
    let reply = browser_command(&request, browser.as_ref()).unwrap_or_else(|| answer(&request));
    resolve_in_frame(frame, id, &reply);
    1
}

/// The same process-message handler for a visible skiff browser: local browser verbs stay on the UI
/// thread, while daemon verbs are answered by a worker and posted back as a UI task. This is what
/// keeps keyboard handling, paints and window control alive when the daemon is slow or wedged.
pub fn received_async(frame: Option<&mut Frame>, message: Option<&mut ProcessMessage>) -> i32 {
    let (Some(frame), Some(message)) = (frame, message) else {
        return 0;
    };
    if userfree_to_string(&message.name()) != MESSAGE {
        return 0;
    }
    let Some(args) = message.argument_list() else {
        return 1;
    };
    let id = args.int(0);
    let request = userfree_to_string(&args.string(1));
    let browser = frame.browser();
    if let Some(reply) = browser_command(&request, browser.as_ref()) {
        resolve_in_frame(frame, id, &reply);
        return 1;
    }
    if let (Some(dispatcher), Some(browser)) = (ASYNC_INVOKE.get(), browser.as_ref()) {
        let browser_id = browser.identifier();
        let dispatcher = Arc::clone(dispatcher);
        let request = request.clone();
        std::thread::spawn(move || {
            let reply = dispatcher(&request);
            crate::app::post_resolve_call(browser_id, id, reply);
        });
        return 1;
    }
    let reply = answer(&request);
    resolve_in_frame(frame, id, &reply);
    1
}

fn resolve_in_frame(frame: &mut Frame, id: i32, reply: &str) {
    let script = format!(
        "window.__skiff_resolve && window.__skiff_resolve({id}, JSON.parse({}))",
        js_literal(reply)
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}
