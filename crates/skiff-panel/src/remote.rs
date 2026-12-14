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
//! **Push is not wired yet.** The old link also received delta frames (`{epoch, pages, gone, roots}`)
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
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Delta {
    /// Orders this frame against what the panel has applied.
    pub epoch: u64,
    /// Page rows to insert or replace, keyed by `id`.
    pub pages: Vec<PageInfo>,
    /// Page ids that left the list.
    pub gone: Vec<u64>,
    /// Root subtrees to replace (or insert) by `id`.
    pub roots: Vec<TagNode>,
    /// Roots that left the forest (a deleted tag, or a broken chain).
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
const READ_VERBS: &[&str] = &["/config", "/forest", "/ctx_pages", "status", "pages"];

/// The link. Rc/RefCell by construction: wasm is main-thread only, no atomics.
pub struct Link {
    delta_listeners: Listeners<Delta>,
    stale_listeners: Listeners<u64>,
    resync_listeners: Listeners<u64>,
    config_listeners: Listeners<serde_json::Map<String, Value>>,
    open_listeners: RefCell<Vec<Box<dyn Fn()>>>,
}

impl Link {
    /// Nothing to connect to: the channel is the browser process this page already runs in. The open
    /// listeners still fire — callers use them as "the page may start asking".
    pub fn from_location() -> Rc<Self> {
        Rc::new(Self {
            delta_listeners: RefCell::new(Vec::new()),
            stale_listeners: RefCell::new(Vec::new()),
            resync_listeners: RefCell::new(Vec::new()),
            config_listeners: RefCell::new(Vec::new()),
            open_listeners: RefCell::new(Vec::new()),
        })
    }

    /// A console write, already narrowed to the keys it moved: apply them where they land on screen.
    pub fn on_delta(&self, f: impl Fn(Delta) + 'static) {
        self.delta_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn on_config(&self, f: impl Fn(serde_json::Map<String, Value>) + 'static) {
        self.config_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn on_stale(&self, f: impl Fn(u64) + 'static) {
        self.stale_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn on_resync(&self, f: impl Fn(u64) + 'static) {
        self.resync_listeners.borrow_mut().push(Box::new(f));
    }

    /// Fire the resync listeners: a write landed, so every surface re-reads what it draws.
    pub fn resynced(&self, epoch: u64) {
        for l in self.resync_listeners.borrow().iter() {
            l(epoch);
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
pub async fn call(verb: &str, args: Value) -> Result<Value, String> {
    let Some(link) = LINK.with(|c| c.borrow().clone()) else {
        return Err(format!("{verb}: link down"));
    };
    let v = link.request(verb, args).await?;
    if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
        // Reads leave the store where it was; anything else moved it. Nothing pushes deltas yet, so a
        // write is followed by a re-read -- one round trip against a view that quietly disagrees with
        // the store.
        if !READ_VERBS.contains(&verb) {
            link.resynced(v.get("epoch").and_then(Value::as_u64).unwrap_or(0));
        }
        return Ok(v);
    }
    let err = v.get("err").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
    Err(format!("{verb}: {err}"))
}

/// A JS error as text (no Display on the web-sys error types).
fn js_err(e: &JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}
