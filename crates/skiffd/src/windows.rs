//! The window inventory: what a daemon needs in order to answer a console click.
//!
//! The verbs that make a row *do* something (`/focus_page`, `/reopen`) need a window, and a window is
//! not something this side can make: an OS window belongs to a browser process, and the daemon may be
//! running with no CEF linked at all. So the direction of the knowledge is reversed — each window
//! **registers** itself here and keeps reporting what it holds, and the daemon answers a click by
//! naming one of those registrations and pushing a request back down it.
//!
//! Which window gets the request is [`decide`], and it is a pure function of two facts: what the
//! windows claim, and what the row is. That is deliberate — the routing is the part of this that can
//! be wrong without any window being open, so it is the part that is testable on its own.
//!
//! Two properties the inventory keeps:
//!
//! - **A registration is a live connection, not a row.** A window is registered for as long as it says
//!   so; a delivery that fails drops it on the spot, and the socket carrier drops it when the
//!   connection ends. There is no timeout to tune and no pid to poll, so a window that died cannot go
//!   on receiving clicks.
//! - **One page id has one window.** Claims carry a sequence number (the inventory's own clock, bumped
//!   per report), and the newest claim wins. A duplicate claim is stale bookkeeping from a window that
//!   has not reported a close yet; the newest report is the one that is not stale. `decide` takes the
//!   maximum, never the first match, so the answer does not depend on how the registry happens to be
//!   ordered.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// One page a window says it is showing. `target_id` is the name the browser gave it (`w7`), which is
/// the only handle that reaches a specific browser inside a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub page_id: u64,
    pub target_id: String,
    /// When this claim was reported (the inventory's clock). Bigger is fresher.
    pub claimed: u64,
}

/// A registered window, as anyone outside this module sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: String,
    pub pid: u32,
    /// The window holds a console tab (`skiff://panel/`). It is the process the click came from, which
    /// is why it is the one asked to open a page nobody holds.
    pub console: bool,
    /// The window's instance number: `0` = main, `N` = sidecar N.
    pub instance: u32,
    /// The page this window currently shows (`0` = none yet): the index highlights every window's
    /// current page, so the inventory carries one per window.
    pub active_page: u64,
    pub pages: Vec<Held>,
}

/// How the daemon reaches one window: a request line in, nothing back (a frame has no answer to give —
/// see `verbs::reopen`). `Err` means the channel is gone, and the caller drops the registration.
pub type Sink = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// What to do with a page, once the inventory has been asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// A window holds it: raise that window and activate that browser.
    Focus { window: String, target_id: String },
    /// Nobody holds it (a closed row, or one whose window died): a window must open `url`. `window` is
    /// the one asked to do it.
    Open { window: String, url: String },
    /// Nothing can act: no window is registered, or there is no url to open.
    Detached,
}

struct Registered {
    info: WindowInfo,
    sink: Sink,
}

#[derive(Default)]
struct Inner {
    windows: Vec<Registered>,
    /// Registration ids are `w1`, `w2`, … — a name a log line can carry. Not reused: an id that came
    /// back would make a dead window's reports land on a live window's registration.
    next: u64,
    /// The claim clock. Bumped once per report, never reset, so a claim's age is comparable.
    clock: u64,
}

/// The registry. Shared (`Arc`) between the verbs, which read it, and the carrier that fills it.
pub struct Inventory {
    inner: Mutex<Inner>,
}

impl Inventory {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
        })
    }

    /// Add a window. `sink` is how a request reaches it; the returned id is what frames name.
    pub fn register(&self, pid: u32, sink: Sink) -> String {
        let mut inner = self.lock();
        inner.next += 1;
        let id = format!("w{}", inner.next);
        inner.windows.push(Registered {
            info: WindowInfo {
                id: id.clone(),
                pid,
                console: false,
                instance: 0,
                active_page: 0,
                pages: Vec::new(),
            },
            sink,
        });
        drop(inner);
        self.notify_inventory();
        id
    }

    /// Replace one window's claim set. `false` means the window is not registered (it said goodbye, or
    /// its connection ended) — a report from a window nobody is listening to is dropped, not resurrected.
    pub fn update(
        &self,
        id: &str,
        pages: Vec<(u64, String)>,
        console: bool,
        instance: u32,
        active_page: u64,
    ) -> bool {
        let mut inner = self.lock();
        inner.clock += 1;
        let claimed = inner.clock;
        let Some(entry) = inner.windows.iter_mut().find(|w| w.info.id == id) else {
            return false;
        };
        entry.info.console = console;
        entry.info.instance = instance;
        entry.info.active_page = active_page;
        entry.info.pages = pages
            .into_iter()
            .filter(|(page_id, _)| *page_id != 0)
            .map(|(page_id, target_id)| Held {
                page_id,
                target_id,
                claimed,
            })
            .collect();
        drop(inner);
        self.notify_inventory();
        true
    }

    /// Forget a window. The lease is the registration itself, so this is also what a failed delivery
    /// and a closed connection call.
    pub fn unregister(&self, id: &str) -> bool {
        let mut inner = self.lock();
        let before = inner.windows.len();
        inner.windows.retain(|w| w.info.id != id);
        let changed = inner.windows.len() != before;
        drop(inner);
        if changed {
            self.notify_inventory();
        }
        changed
    }

    /// Push the inventory to every console window: the index rows and the `p` list draw their
    /// main-square / numbered-sidecar markers from it without polling.
    fn notify_inventory(&self) {
        let request =
            json!({ "verb": "/windows_changed", "windows": self.inventory_rows() }).to_string();
        self.broadcast_console(&request);
    }

    fn inventory_rows(&self) -> Vec<Value> {
        self.lock()
            .windows
            .iter()
            .map(|w| {
                json!({
                    "id": w.info.id,
                    "pid": w.info.pid,
                    "console": w.info.console,
                    "instance": w.info.instance,
                    "active_page": w.info.active_page,
                    "pages": w.info.pages.iter().map(|h| json!({
                        "page_id": h.page_id,
                        "target_id": h.target_id,
                    })).collect::<Vec<Value>>(),
                })
            })
            .collect()
    }

    /// The registered windows, in registration order.
    pub fn windows(&self) -> Vec<WindowInfo> {
        self.lock().windows.iter().map(|w| w.info.clone()).collect()
    }

    /// Push one request line at a window. A sink that refuses takes its registration with it: the next
    /// click must not be routed to a window that is not there.
    pub fn deliver(&self, id: &str, request: &str) -> Result<(), String> {
        let sink = {
            let inner = self.lock();
            match inner.windows.iter().find(|w| w.info.id == id) {
                Some(entry) => Arc::clone(&entry.sink),
                None => return Err(format!("window {id} is not registered")),
            }
        };
        // The lock is not held across the write: a socket carrier's write can block, and the frame is
        // going to a different process whose only business is that line.
        match sink(request) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.unregister(id);
                Err(e)
            }
        }
    }

    /// Send a frame to every registered window.
    pub fn broadcast(&self, request: &str) {
        let ids: Vec<String> = self
            .lock()
            .windows
            .iter()
            .map(|w| w.info.id.clone())
            .collect();
        for id in ids {
            let _ = self.deliver(&id, request);
        }
    }

    /// Send a frame to every registered window that holds a console tab.
    ///
    /// A delta belongs to the console, and there may be more than one console window; a failed
    /// delivery drops that registration (see [`deliver`](Self::deliver)) without touching the rest.
    pub fn broadcast_console(&self, request: &str) {
        let ids: Vec<String> = self
            .lock()
            .windows
            .iter()
            .filter(|w| w.info.console)
            .map(|w| w.info.id.clone())
            .collect();
        for id in ids {
            let _ = self.deliver(&id, request);
        }
    }

    /// What to do with `page_id`. `url` is the row's address, used only when nobody holds it.
    pub fn decide(&self, page_id: u64, url: &str) -> Decision {
        decide(&self.windows(), page_id, url)
    }

    /// The inventory as an answer body (`/windows`).
    pub fn to_json(&self) -> Value {
        json!({ "windows": self.inventory_rows() })
    }

    /// A poisoned lock is a panic in another thread, not a wrong answer here: the inventory is a plain
    /// Vec of plain data, so recovering it is the conservative reading (a dead daemon would be worse
    /// than a stale one).
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The routing decision. Pure, so a wrong answer is a failing test rather than a click that does
/// nothing.
///
/// The order is the whole story:
///
/// 1. **A window claims the page** → focus it, at the target the *window* names. The window's claim is
///    fresher than the row's `target_id` (a page that navigated in place keeps its row and gets a new
///    view of itself), and the window is the only side that can turn a target into a tab.
/// 2. **Nobody claims it** → open it. A closed row and a row whose window has gone are the same case
///    from the reader's side, and both mean "make this visible again".
/// 3. **No window at all** → nothing to ask. A daemon with no browser cannot make an OS window, and
///    pretending otherwise would be the click-does-nothing bug in a new place.
///
/// The opener is the *console's* window when there is one: the click came from that console, its
/// process already has a CEF task queue and its window is the one under the pointer. Otherwise the
/// first registration — there is still exactly one answer, which is what matters.
pub fn decide(windows: &[WindowInfo], page_id: u64, url: &str) -> Decision {
    // The newest claim wins; `max_by_key` keeps the first of equal claims, so registration order only
    // breaks a tie the clock could not.
    let holder = windows
        .iter()
        .filter_map(|w| {
            w.pages
                .iter()
                .find(|h| h.page_id == page_id)
                .map(|h| (w, h))
        })
        .max_by_key(|(_, h)| h.claimed);
    if let Some((window, held)) = holder {
        return Decision::Focus {
            window: window.id.clone(),
            target_id: held.target_id.clone(),
        };
    }
    let url = url.trim();
    if url.is_empty() {
        return Decision::Detached;
    }
    let opener = windows
        .iter()
        .find(|w| w.console)
        .or_else(|| windows.first());
    match opener {
        Some(window) => Decision::Open {
            window: window.id.clone(),
            url: url.to_string(),
        },
        None => Decision::Detached,
    }
}

// The inventory as the window layer sees it. The trait lives in `skiff-window` (a window must be able
// to name what it reports to without depending on the daemon); this impl is the daemon agreeing, and
// it is in the library rather than the binary because that is where the type is local.
#[cfg(feature = "window")]
impl skiff_window::Registry for Inventory {
    fn register(&self, pid: u32, sink: skiff_window::Sink) -> String {
        Inventory::register(self, pid, sink)
    }

    fn update(
        &self,
        id: &str,
        pages: Vec<(u64, String)>,
        console: bool,
        instance: u32,
        active_page: u64,
    ) -> bool {
        Inventory::update(self, id, pages, console, instance, active_page)
    }

    fn unregister(&self, id: &str) -> bool {
        Inventory::unregister(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(page_id: u64, target: &str, claimed: u64) -> Held {
        Held {
            page_id,
            target_id: target.to_string(),
            claimed,
        }
    }

    fn window(id: &str, console: bool, pages: Vec<Held>) -> WindowInfo {
        WindowInfo {
            id: id.to_string(),
            pid: 1,
            console,
            instance: 0,
            active_page: 0,
            pages,
        }
    }

    #[test]
    fn a_held_page_is_focused_at_the_window_that_claims_it() {
        let windows = vec![
            window("w1", true, vec![held(4, "w2", 1)]),
            window("w2", false, vec![held(9, "w5", 2)]),
        ];
        assert_eq!(
            decide(&windows, 9, "https://example.org/"),
            Decision::Focus {
                window: "w2".into(),
                target_id: "w5".into()
            }
        );
    }

    #[test]
    fn the_newest_claim_wins_a_duplicate() {
        let windows = vec![
            window("w1", false, vec![held(4, "w2", 1)]),
            window("w2", true, vec![held(4, "w9", 7)]),
        ];
        assert_eq!(
            decide(&windows, 4, "https://example.org/"),
            Decision::Focus {
                window: "w2".into(),
                target_id: "w9".into()
            }
        );
    }

    #[test]
    fn an_unclaimed_page_opens_in_the_console_window() {
        let windows = vec![
            window("w1", false, vec![]),
            window("w2", true, vec![held(4, "w3", 2)]),
        ];
        assert_eq!(
            decide(&windows, 7, "https://example.org/a"),
            Decision::Open {
                window: "w2".into(),
                url: "https://example.org/a".into()
            }
        );
    }

    #[test]
    fn without_a_console_the_first_window_opens_it() {
        let windows = vec![window("w1", false, vec![]), window("w2", false, vec![])];
        assert_eq!(
            decide(&windows, 7, "https://example.org/b"),
            Decision::Open {
                window: "w1".into(),
                url: "https://example.org/b".into()
            }
        );
    }

    #[test]
    fn no_window_is_detached() {
        assert_eq!(decide(&[], 7, "https://example.org/"), Decision::Detached);
    }

    #[test]
    fn an_empty_url_is_detached() {
        let windows = vec![window("w1", true, vec![])];
        assert_eq!(decide(&windows, 7, "  "), Decision::Detached);
    }

    #[test]
    fn a_registration_that_refuses_a_frame_is_dropped() {
        let inventory = Inventory::new();
        let id = inventory.register(7, Arc::new(|_| Err("pipe closed".into())));
        assert_eq!(inventory.windows().len(), 1);
        let err = inventory.deliver(&id, "{}").unwrap_err();
        assert_eq!(err, "pipe closed");
        assert!(inventory.windows().is_empty());
    }

    #[test]
    fn a_report_from_an_unregistered_window_changes_nothing() {
        let inventory = Inventory::new();
        assert!(!inventory.update("w9", vec![(4, "w1".into())], false, 0, 0));
        assert!(inventory.windows().is_empty());
    }
}
