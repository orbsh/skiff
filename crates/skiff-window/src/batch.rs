//! Many pages, one process, no windows (ADR-0008's batch half).
//!
//! The single-page path is a key press in a tab. The batch path is the migration: a store full of pages
//! that should become files. Both need the same thing — a real browser with the real session, so a page
//! behind a login exports as the logged-in version — and neither needs pixels, so neither needs off-screen
//! rendering (ADR-0007).
//!
//! So: a browser per url, created **without a window** (`browser_host_create_browser` with an empty
//! `WindowInfo`), which is the cheap shape — no window, no view, no compositor, no focus. The page's own
//! scripts run as always, `markdown.js` included, and the export rides the ordinary channel back to
//! `skiffd::verbs` — the file is written by the same code that writes a hand-made export.
//!
//! One at a time, in order: a queue of pages that runs a browser each, because a hundred pages loaded at
//! once is a hundred renderers and a machine that stops answering.

use std::cell::RefCell;
use std::sync::mpsc::Sender;

use cef::*;

/// What the queue is doing right now.
struct Queue {
    urls: Vec<String>,
    /// The url being loaded, or `None` when the queue is finished.
    next: usize,
    browser: Option<Browser>,
    /// How many pages produced an answer (the verbs write the files; this is the count for the report).
    done: usize,
    errors: Vec<String>,
    /// A page is in flight. A watchdog that finds this still true is a page that will not finish.
    loading: bool,
    /// The page's export reached the verbs, so a file exists for it.
    exported: bool,
    /// Answer with the markdown itself instead of writing files (the `md --stdout` path): no file is
    /// written and the page's text travels back in `results`.
    inline: bool,
    /// `{url, title, markdown}` for each page when `inline` is set.
    results: Vec<serde_json::Value>,
    /// A capture inside the running browser process answers its control request and leaves the
    /// message loop alone; an offline `skiffd md` has no reply and quits when the queue ends.
    reply: Option<Sender<Result<String, String>>>,
}

thread_local! {
    static QUEUE: RefCell<Option<Queue>> = const { RefCell::new(None) };
}

pub const SETTLE_MS: i64 = 1200;
const WATCHDOG_MS: i64 = 30_000;
const EXPORT_DEADLINE_MS: i64 = 10_000;

/// Load every url in turn, exporting each one, and answer one line of JSON per page.
pub fn run(cache_dir: &std::path::Path, urls: Vec<String>, inline: bool) -> Result<String, String> {
    if urls.is_empty() {
        return Err("no urls".into());
    }
    QUEUE.with(|slot| {
        *slot.borrow_mut() = Some(Queue {
            urls,
            next: 0,
            browser: None,
            done: 0,
            errors: Vec::new(),
            loading: false,
            exported: false,
            inline,
            results: Vec::new(),
            reply: None,
        });
    });
    crate::boot(cache_dir)?;
    let answer = RESULT.with(|slot| slot.borrow_mut().take());
    answer.unwrap_or_else(|| Err("the batch never produced an answer".to_string()))
}

thread_local! {
    static RESULT: RefCell<Option<Result<String, String>>> = const { RefCell::new(None) };
}

/// The context is ready: if a batch was queued, it owns this process instead of a window.
pub fn start() -> bool {
    let queued = QUEUE.with(|slot| slot.borrow().is_some());
    if queued {
        advance();
    }
    queued
}

/// Run a markdown-export batch inside the running browser process: every hidden browser shares the
/// windows' profile and RequestContext, so a logged-in page exports the way the reader sees it.
pub fn embedded(urls: Vec<String>, inline: bool) -> Result<String, String> {
    let (reply, answer) = std::sync::mpsc::channel();
    let per_page = (WATCHDOG_MS + SETTLE_MS) as u64;
    let budget = (urls.len() as u64 * per_page).saturating_add(35_000).max(60_000);
    let mut task = StartBatch::new(urls, inline, reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    answer
        .recv_timeout(std::time::Duration::from_millis(budget))
        .map_err(|_| "the browser process did not answer the batch request".to_string())?
}

wrap_task! {
    struct StartBatch {
        urls: Vec<String>,
        inline: bool,
        reply: Sender<Result<String, String>>,
    }

    impl Task {
        fn execute(&self) {
            let busy = QUEUE.with(|slot| slot.borrow().is_some());
            if busy {
                let _ = self.reply.send(Err("a batch export is already running".into()));
                return;
            }
            QUEUE.with(|slot| {
                *slot.borrow_mut() = Some(Queue {
                    urls: self.urls.clone(),
                    next: 0,
                    browser: None,
                    done: 0,
                    errors: Vec::new(),
                    loading: false,
                    exported: false,
                    inline: self.inline,
                    results: Vec::new(),
                    reply: Some(self.reply.clone()),
                });
            });
            RESULT.with(|slot| *slot.borrow_mut() = None);
            advance();
        }
    }
}

/// Start the browser for the next url, or finish.
fn advance() {
    let (url, index, total) = QUEUE.with(|slot| {
        let mut queue = slot.borrow_mut();
        let Some(queue) = queue.as_mut() else {
            return (None, 0, 0);
        };
        if queue.next >= queue.urls.len() {
            return (None, queue.next, queue.urls.len());
        }
        let url = queue.urls[queue.next].clone();
        queue.next += 1;
        (Some(url), queue.next, queue.urls.len())
    });
    let Some(url) = url else {
        finish();
        return;
    };
    eprintln!("[{index}/{total}] {url}");
    // No window: `WindowInfo::default()` is a browser with nothing to draw into. Its page still runs,
    // still loads, still has a DOM — which is all an export needs.
    let mut client = BatchClient::new();
    let info = WindowInfo::default();
    let settings = crate::app::paper_settings();
    let target = CefString::from(url.as_str());
    // An asynchronous create: the browser arrives in `on_after_created`, not here.
    browser_host_create_browser(
        Some(&info),
        Some(&mut client),
        Some(&target),
        Some(&settings),
        None,
        None,
    );
    QUEUE.with(|slot| {
        if let Some(queue) = slot.borrow_mut().as_mut() {
            queue.loading = true;
        }
    });
    // Every page gets a deadline of its own: a page that never finishes loading must not hold the queue.
    let mut watchdog = Watchdog::new();
    post_delayed_task(ThreadId::UI, Some(&mut watchdog), WATCHDOG_MS);
    // And a shorter one for a page that loaded but whose export never came back: the page is broken, not
    // slow, and the queue is the thing that must not pay for it.
    let mut stuck = Watchdog::new();
    post_delayed_task(ThreadId::UI, Some(&mut stuck), EXPORT_DEADLINE_MS);
}

/// One page's export reached the verbs, so its file exists and the browser may close.
///
/// Closing here rather than on a timer is what makes the batch correct rather than merely fast: the
/// page's export is a promise (it asks for rules first), and a browser closed on a fixed delay is a
/// browser that may be killed between the two messages.
pub fn note_export(answer: &str) {
    let browser = QUEUE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(queue) = slot.as_mut() else {
            return None;
        };
        queue.exported = true;
        if queue.inline {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(answer) {
                if let Some(markdown) = value.get("markdown").and_then(|v| v.as_str()) {
                    queue.results.push(serde_json::json!({
                        "url": value.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                        "title": value.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                        "markdown": markdown,
                    }));
                }
            }
        }
        queue.browser.take()
    });
    if let Some(browser) = browser {
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
    }
}

fn finish() {
    let (answer, reply) = QUEUE.with(|slot| {
        let queue = slot.borrow_mut().take();
        let reply = queue.as_ref().and_then(|q| q.reply.clone());
        let answer = queue.map(|queue| {
            serde_json::json!({
                "ok": queue.done,
                "requested": queue.urls.len(),
                "errors": queue.errors,
                "results": queue.results,
            })
            .to_string()
        });
        (answer, reply)
    });
    let out = match answer {
        Some(line) => Ok(line),
        None => Err("no queue".to_string()),
    };
    if let Some(reply) = reply {
        let _ = reply.send(out);
        return;
    }
    RESULT.with(|slot| *slot.borrow_mut() = Some(out));
    // Leaving the loop from inside a browser callback is re-entrancy CEF traps on; a task is the way out.
    let mut end = EndQueue::new();
    post_delayed_task(ThreadId::UI, Some(&mut end), 0);
}

/// The page finished loading: ask it to export itself, then move on. The export travels the ordinary
/// channel (`/export_md` → `skiffd::verbs`), so there is no second copy of the writing code.
fn export_this_page(browser: Option<&mut Browser>) {
    let Some(browser) = browser else { return };
    let Some(frame) = browser.main_frame() else {
        return;
    };
    // Two injections, no page-side round trip: the rules come from the daemon in this process (the page
    // cannot read the store), and the export goes back the same channel a keypress uses.
    let url = crate::ipc::userfree_to_string(&frame.url());
    let rules = crate::ipc::daemon(&format!(
        r#"{{"verb":"/extract_for","url":{}}}"#,
        json_str(&url)
    ));
    if let Ok(answer) = serde_json::from_str::<serde_json::Value>(&rules) {
        let rules_value = answer.get("rules").cloned().unwrap_or_else(|| serde_json::json!({}));
        let pipeline_value = answer.get("pipeline").cloned().unwrap_or_else(|| serde_json::json!([]));
        let push = format!("window.__skiff_rules && window.__skiff_rules({rules_value}, {pipeline_value})");
        frame.execute_java_script(Some(&CefString::from(push.as_str())), None, 0);
    }
    // Inline mode: the page asks the verbs for the markdown text instead of a written file.
    let inline = QUEUE.with(|slot| slot.borrow().as_ref().is_some_and(|queue| queue.inline));
    if inline {
        let flag = CefString::from("window.__skiff_export_inline = true");
        frame.execute_java_script(Some(&flag), None, 0);
    }
    let call = CefString::from("window.__skiff_export_now && window.__skiff_export_now()");
    frame.execute_java_script(Some(&call), None, 0);
}

/// A JSON string literal, quotes and backslashes escaped: a url is not trusted input here.
fn json_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

wrap_load_handler! {
    struct BatchLoad;

    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _code: i32) {
            // A page that is still painting has not finished growing its document; the export is a walk,
            // so it waits for the layout to settle rather than racing it.
            let mut settle = Settle::new();
            post_delayed_task(ThreadId::UI, Some(&mut settle), SETTLE_MS);
            // The browser is the current one; keep the reference for the task.
            if let Some(browser) = browser {
                BATCH_BROWSER.with(|slot| *slot.borrow_mut() = crate::app::retain_browser(browser));
            }
        }
    }
}

thread_local! {
    static BATCH_BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
}

// The page has settled: export, close the browser, start the next one.
wrap_task! {
    struct Settle {}
    impl Task {
        fn execute(&self) {
            let browser = BATCH_BROWSER.with(|slot| slot.borrow_mut().take());
            if let Some(mut browser) = browser {
                export_this_page(Some(&mut browser));
                // Closing the browser is what advances the queue: `on_before_close` fires next.
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
        }
    }
}

// A page that will not finish loading is a page that must not hold the queue.
wrap_task! {
    struct Watchdog {}
    impl Task {
        fn execute(&self) {
            let stuck = QUEUE.with(|slot| {
                let mut slot = slot.borrow_mut();
                let Some(queue) = slot.as_mut() else { return None };
                if !queue.loading || queue.exported {
                    return None;
                }
                if let Some(url) = queue.urls.get(queue.next.saturating_sub(1)) {
                    queue.errors.push(format!("timeout: {url}"));
                }
                queue.browser.take()
            });
            if let Some(browser) = stuck {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
        }
    }
}

wrap_task! {
    struct EndQueue {}
    impl Task {
        fn execute(&self) {
            quit_message_loop();
        }
    }
}

wrap_life_span_handler! {
    struct BatchLife;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            // The browser is created asynchronously, so this — not the return of the create call — is
            // where the queue learns which browser it is waiting on.
            if let Some(browser) = browser.as_ref() {
                let retained = crate::app::retain_browser(browser);
                QUEUE.with(|slot| {
                    if let Some(queue) = slot.borrow_mut().as_mut() {
                        queue.browser = retained;
                    }
                });
            }
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let _ = browser;
            let more = QUEUE.with(|slot| {
                let mut slot = slot.borrow_mut();
                let Some(queue) = slot.as_mut() else { return false };
                if queue.exported {
                    queue.done += 1;
                } else {
                    if let Some(url) = queue.urls.get(queue.next.saturating_sub(1)) {
                        queue.errors.push(format!("no export: {url}"));
                    }
                }
                queue.loading = false;
                queue.exported = false;
                queue.browser = None;
                queue.next < queue.urls.len()
            });
            // Closing is what advances the queue, whether the page finished or the watchdog closed it.
            if more {
                advance();
            } else {
                finish();
            }
        }
    }
}

wrap_client! {
    struct BatchClient {}

    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(crate::app::request_handler())
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(BatchLoad::new())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(BatchLife::new())
        }

        // The page's messages are the store's verbs; the ordinary browser client handles them, and this
        // one has no window to point them at.
        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            // `frame` is the one the message came from; the verbs need it to answer into that page.
            let _ = browser;
            crate::ipc::received(frame, message)
        }
    }
}
