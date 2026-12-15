//! The panel's one link to skiffd: CEF's process messages, not a socket.
//!
//! The console used to hold a WebSocket open to `127.0.0.1:9300` for its verbs, with a second port
//! serving its own assets. Both are gone — the assets come from `skiff://` (skiff-window's `panel`
//! module) and the verbs travel as CEF process messages, inside the process that owns the store
//! (ADR-0002). What is left on this side is one promise per call: the native hop is asynchronous by
//! construction, because a process message cannot answer its own sender.
//!
//! The JS half is in `index.html`: it keeps the pending map and turns the native `__skiff_resolve`
//! into a promise settlement, so this side only awaits a `Promise<string>` of JSON.
//!
//! **Push is not wired yet.** The old link also received delta frames (`{pages, gone, roots}`)
//! shaped by mudrad, and the console still registers those listeners. skiffd has no push producer today
//! — nothing watches store writes to shape a delta — so the listeners exist and never fire. The first
//! producer to exist decides the frame, once, here.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::http::{PageInfo, TagNode};

/// One push frame's content: the rows a store write moved.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct Delta {
    /// Page rows to insert or replace, keyed by `id`.
    #[serde(default)]
    pub pages: Vec<PageInfo>,
    /// Page ids that left the list.
    #[serde(default)]
    pub gone: Vec<u64>,
    /// Root subtrees to replace (or insert) by `id`.
    #[serde(default)]
    pub roots: Vec<TagNode>,
    /// Roots that left the forest (a deleted tag, or a broken chain).
    #[serde(default)]
    pub roots_gone: Vec<u32>,
}

/// Push-list callback bags.
type Listeners<T> = RefCell<Vec<Box<dyn Fn(T)>>>;

#[wasm_bindgen]
extern "C" {
    /// Defined in `index.html`: one pending promise per call, settled by `__skiff_resolve`.
    #[wasm_bindgen(js_name = __skiff_request)]
    fn request_js(request: &str) -> js_sys::Promise;
}

/// Verbs that only read. Everything else is a write, and a write is followed by a resync.
const READ_VERBS: &[&str] = &[
    "/config",
    "/forest",
    "/ctx_pages",
    "status",
    "pages",
    // Not store verbs at all: the console publishing its surfaces, and the chrome being told to redraw.
    "/sections",
    "/chrome_changed",
    // Who is on screen: the browser process answers it, no store involved.
    "/active_page",
];

/// The link. Rc/RefCell by construction: wasm is main-thread only, no atomics.
pub struct Link {
    delta_listeners: Listeners<Delta>,
    resync_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    config_listeners: Listeners<serde_json::Map<String, Value>>,
    open_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    /// The config as this page last saw it. A write is followed by a re-read, and only the keys that
    /// moved are handed to the listeners.
    last_config: RefCell<Option<serde_json::Map<String, Value>>>,
}

impl Link {
    /// Nothing to connect to: the channel is the browser process this page already runs in. The open
    /// listeners still fire — callers use them as "the page may start asking".
    pub fn from_location() -> Rc<Self> {
        Rc::new(Self {
            delta_listeners: RefCell::new(Vec::new()),
            resync_listeners: RefCell::new(Vec::new()),
            config_listeners: RefCell::new(Vec::new()),
            open_listeners: RefCell::new(Vec::new()),
            last_config: RefCell::new(None),
        })
    }

    /// A console write, already narrowed to the keys it moved: apply them where they land on screen.
    pub fn on_delta(&self, f: impl Fn(Delta) + 'static) {
        self.delta_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn on_config(&self, f: impl Fn(serde_json::Map<String, Value>) + 'static) {
        self.config_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn on_resync(&self, f: impl Fn() + 'static) {
        self.resync_listeners.borrow_mut().push(Box::new(f));
    }

    /// Fire the resync listeners: every surface re-reads what it draws.
    pub fn resynced(&self) {
        for l in self.resync_listeners.borrow().iter() {
            l();
        }
    }

    /// Run the delta listeners over one frame the daemon pushed.
    pub fn delivered(&self, delta: Delta) {
        for l in self.delta_listeners.borrow().iter() {
            l(delta.clone());
        }
    }

    /// A write landed and this page knows only that something moved (the rows themselves arrive as
    /// the daemon's delta frame): fire the listeners with an empty frame so the surfaces that are
    /// not tree rows — hook, adblock, extractor, setting — read again, and the tree patch no-ops.
    pub fn touched(&self) {
        self.delivered(Delta::default());
    }

    /// Re-read `/config` and hand the listeners the keys that moved. `true` when something moved —
    /// the only moment the chrome in other tabs has to be told to re-read its numbers.
    ///
    /// Nothing pushes config in skiff — one process, and the writer is the notifier — so the listeners
    /// used to exist and never fire: a setting written on the `SETTING` surface left every consumer of
    /// it (the theme, the indent, the strip's own numbers) drawing the value it had at load, for the
    /// rest of the page's life. The diff is why a push still looks like a push, and why a key that did
    /// not move is not repainted.
    pub async fn refresh_config(self: &Rc<Self>) -> bool {
        let Ok(answer) = self.request("/config", Value::Null).await else {
            return false;
        };
        let Some(next) = answer.get("config").and_then(|c| c.as_object()).cloned() else {
            return false;
        };
        let changed: serde_json::Map<String, Value> = {
            let last = self.last_config.borrow();
            match last.as_ref() {
                // A baseline, not a change: the page read `/config` on load and `remember_config`
                // stored it; reaching None here means nothing was read yet.
                None => {
                    drop(last);
                    *self.last_config.borrow_mut() = Some(next);
                    return false;
                }
                Some(last) => next
                    .iter()
                    .filter(|(key, value)| last.get(*key) != Some(*value))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            }
        };
        *self.last_config.borrow_mut() = Some(next);
        if changed.is_empty() {
            return false;
        }
        for l in self.config_listeners.borrow().iter() {
            l(changed.clone());
        }
        true
    }

    /// Keep what a `/config` read answered, so the next write's diff is against the loaded values.
    fn remember_config(&self, answer: &Value) {
        if let Some(next) = answer.get("config").and_then(|c| c.as_object()) {
            *self.last_config.borrow_mut() = Some(next.clone());
        }
    }

    pub fn on_open(&self, f: impl Fn() + 'static) {
        self.open_listeners.borrow_mut().push(Box::new(f));
    }

    /// Fire the open listeners. Called once, after the last one is registered.
    pub fn opened(&self) {
        for l in self.open_listeners.borrow().iter() {
            l();
        }
    }

    /// One verb request. Errors name the verb and why — the same text the socket carrier produced.
    pub async fn request(self: &Rc<Self>, verb: &str, args: Value) -> Result<Value, String> {
        // Arguments ride at the top level with the verb: the dispatcher reads one object either way,
        // and the socket carrier has always sent that shape.
        let mut body = match args {
            Value::Object(map) => map,
            Value::Null => serde_json::Map::new(),
            other => {
                let mut map = serde_json::Map::new();
                map.insert("args".to_string(), other);
                map
            }
        };
        body.insert("verb".to_string(), Value::String(verb.to_string()));
        let text = Value::Object(body).to_string();

        let promise = request_js(&text);
        let settled = JsFuture::from(promise)
            .await
            .map_err(|e| format!("{verb}: {}", js_err(&e)))?;
        let reply = settled.as_string().unwrap_or_default();
        let value: Value =
            serde_json::from_str(&reply).map_err(|e| format!("{verb}: decode: {e}"))?;
        Ok(value)
    }
}

// The one link the page keeps: a `thread_local` because wasm is single-threaded and every module that
// issues a verb wants it without threading an `Rc` through the view tree.
thread_local! {
    static LINK: RefCell<Option<Rc<Link>>> = const { RefCell::new(None) };
}

/// Register the page's link (once, at startup).
pub fn set_link(link: Rc<Link>) {
    LINK.with(|c| *c.borrow_mut() = Some(link));
}

/// A verb, sent over the page's link. `Err` carries the verb's own error text — `{"ok":false,"err":…}`
/// is not a transport failure and must read like the failure the CLI prints.
///
/// A write moves rows the daemon reports in one delta frame (the `/delta` frame it pushes down the
/// window lease, applied by `__skiff_delta`): the page does not re-read the tree or the page list.
/// What is left here is what a delta does not carry — the tick that wakes the views which are not
/// tree rows, and the config re-read that turns a setting into the pixels it draws.
pub async fn call(verb: &str, args: Value) -> Result<Value, String> {
    let link = link()?;
    let v = link.request(verb, args).await?;
    if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
        if verb == "/config" {
            link.remember_config(&v);
        }
        if !READ_VERBS.contains(&verb) {
            link.touched();
            // A write can also move a setting, and a setting is drawn (the theme, the indent, the
            // strip's own numbers). Re-reading the config here is what makes a change reach the screen
            // without a reload; the chrome in the other tabs is only told when a key actually moved.
            if link.refresh_config().await {
                let _ = link.request("/chrome_changed", Value::Null).await;
            }
        }
        return Ok(v);
    }
    let err = v.get("err").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
    Err(format!("{verb}: {err}"))
}

/// The page's link, or why there is none.
fn link() -> Result<Rc<Link>, String> {
    LINK.with(|c| c.borrow().clone())
        .ok_or_else(|| "link down".to_string())
}

/// A JS error as text (no Display on the web-sys error types).
fn js_err(e: &JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}
