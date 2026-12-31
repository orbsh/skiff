//! The verbs: one dispatcher, more than one carrier.
//!
//! `{"verb": "…"}` in, `{"ok": …}` out. The unix socket carries that as one line in, one line out
//! (`skiff` the CLI); CEF's process messages carry the same string for the console (`skiff://panel/`).
//! Both end here on purpose: a verb must behave the same whoever asks, and a second dispatch table
//! would be a second set of bugs.
//!
//! The answer shapes are the contract — they are what the console (`crates/skiff-panel/ui`) and
//! what the CLI prints. The console's read verbs were ported from mudrad's control plane with
//! their shapes unchanged, which is why the console needed nothing but a new transport.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use skiff_store::lifecycle::TargetInfo;
use skiff_store::{Page, PageKey, SkiffStore, is_document_url, url_base};

use crate::windows::{Decision, Inventory};

const FEED_INTERVAL_MS: u64 = 30 * 60 * 1000;
const FEED_MAX_ENTRIES: usize = 100;

/// URL prefixes the console never shows (`pages.exclude` in the config extends this).
const BUILTIN_EXCLUSIONS: &[&str] = &[
    "chrome://",
    "chrome-extension://",
    "chrome-untrusted://",
    "devtools://",
    "about:",
    "skiff://",
    // Our transient load-error pages are `data:text/html` documents, never archive rows.
    "data:",
];

/// The dispatcher. It holds the store and the merged config, both read on CEF's UI thread — the thread
/// that opened them — so nothing here is shared across threads or locked.
pub struct Verbs {
    store: SkiffStore,
    config: Value,
    /// The file layers before store overrides: reloading a setting folds the store rows over this
    /// again, so clearing an override restores the file's value instead of keeping the old number.
    base_config: Value,
    /// Where an exported page lands (`<data>/md`): the page sends text, this side owns the place.
    data_dir: std::path::PathBuf,
    /// The instance row this process owns, created on the first page it opens. One process is one
    /// instance: the windows are its targets, which is exactly what the store's model says.
    instance: Option<u32>,
    /// The windows that will act on `/focus_page` and `/reopen`. `None` is a build with no window
    /// layer: every verb that needs a window then says so instead of pretending.
    inventory: Option<Arc<Inventory>>,
    /// Page ids whose thumbnail capture is already running in a background child; one capture per
    /// page, not one per hover/activation.
    capturing: Arc<Mutex<std::collections::HashSet<u64>>>,
    /// The endpoint this daemon actually bound (`--socket` wins over config); used to find the
    /// browser process control socket beside it for `/exec_js` and shared-profile captures.
    daemon_socket: Option<std::path::PathBuf>,
}

impl Verbs {
    pub fn new(store: SkiffStore, config: Value, data_dir: std::path::PathBuf) -> Self {
        let mut verbs = Self {
            store,
            config: config.clone(),
            base_config: config,
            data_dir,
            instance: None,
            inventory: None,
            capturing: Arc::new(Mutex::new(std::collections::HashSet::new())),
            daemon_socket: None,
        };
        // Store overrides are part of the config, not a second view of it: apply them before the
        // first request so `/config` and every reader agree from the start.
        verbs.reload_config();
        verbs.migrate_legacy_proxy();
        verbs.seed_profile_defaults();
        verbs
    }

    /// The browser's proxy rules are now the explicit source of truth. A legacy
    /// `browserProxy` setting (the old single-proxy fallback) migrates once to a `*` rule, so the
    /// proxy page reflects what actually routes traffic.
    fn migrate_legacy_proxy(&mut self) {
        let empty = self
            .store
            .proxy_rules_all()
            .map(|rows| rows.is_empty())
            .unwrap_or(false);
        if !empty {
            return;
        }
        let legacy = self
            .config
            .get("browserProxy")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty() && !matches!(*p, "none" | "off"))
            .map(str::to_string);
        let Some(proxy) = legacy else {
            return;
        };
        let Ok(proxy) = crate::rules::validate_proxy(&proxy) else {
            return;
        };
        if self
            .store
            .proxy_rule_upsert("default", "*", &proxy, 1, now_ms())
            .is_ok()
        {
            let _ = self.store.setting_delete("browserProxy");
            self.reload_config();
        }
    }

    /// Built-in page profiles that turn on markdown capture for blog-like pages and WeChat official
    /// accounts. Seeded once (state slot `PROFILE_SEEDED`); the rows are ordinary editable profiles.
    fn seed_profile_defaults(&mut self) {
        if self
            .store
            .state_text(skiff_store::state::PROFILE_SEEDED)
            .map(|v| !v.is_empty())
            .unwrap_or(false)
        {
            return;
        }
        let defaults = [
            (
                "wechat",
                "{\"domain\":\"mp.weixin.qq.com\",\"selector\":\"\",\"text\":\"\",\"margin\":0,\"generate_md\":true}",
            ),
            (
                "blog",
                "{\"domain\":\"*\",\"selector\":\"article:not(.md-doc)\",\"text\":\"\",\"margin\":0,\"generate_md\":true}",
            ),
        ];
        for (name, matches) in defaults {
            if self
                .store
                .profile_by_name(name)
                .map(|row| row.is_none())
                .unwrap_or(false)
            {
                let _ =
                    self.store
                        .profile_upsert(name, matches, "anthropic", "web", 0, 1, now_ms());
            }
        }
        let _ = self
            .store
            .put_state_text(skiff_store::state::PROFILE_SEEDED, "1");
    }

    /// Refold the store's setting overrides over the file layers. Called at startup and after
    /// `/setting_set` or `/setting_reset`: `self.config` is what `/config` serves and what the
    /// daemon's own readers (`exclusions`, `setting_ls`) consult, so a write has to move it now.
    /// Returns whether the merged config actually changed.
    fn reload_config(&mut self) -> bool {
        let overrides: Vec<(String, String)> = match self.store.settings_all() {
            Ok(rows) => rows.into_iter().map(|(_, r)| (r.key, r.value)).collect(),
            Err(e) => {
                eprintln!("config: cannot read setting overrides: {e}");
                return false;
            }
        };
        let mut cfg = self.base_config.clone();
        let refused = crate::config::apply_overrides(&mut cfg, &overrides);
        if !refused.is_empty() {
            eprintln!("config: ignored override(s): {}", refused.join(", "));
        }
        let changed = self.config != cfg;
        self.config = cfg;
        changed
    }

    /// Every window draws some piece of the config (rail, scroll, hints, omnibar, console theme):
    /// a config write is a push, not a note for the next reload.
    fn publish_config(&self) {
        let Some(inventory) = self.inventory.as_ref() else {
            return;
        };
        let frame =
            json!({ "verb": "/config_changed", "config": self.config_for_browser() }).to_string();
        inventory.broadcast(&frame);
    }

    /// The merged config plus the enabled proxy-rule list, for the browser process. Rules live in
    /// their own store table; carrying them in the same push keeps the proxy preference one frame.
    fn proxy_rules_json(&self) -> Vec<Value> {
        self.store
            .proxy_rules_all()
            .map(|rows| {
                rows.into_iter()
                    .map(|(k, r)| {
                        json!({
                            "id": k.id,
                            "name": r.name,
                            "domain": r.domain,
                            "proxy": r.proxy,
                            "enabled": r.enabled,
                            "updated_at": r.updated_at,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn config_for_browser(&self) -> Value {
        let mut cfg = self.config.clone();
        if let Some(obj) = cfg.as_object_mut() {
            obj.insert("proxyRules".into(), json!(self.proxy_rules_json()));
        }
        cfg
    }

    /// The effective ad-filter list: enabled store rules first, then the hand-written
    /// `<config>/adblock.txt` lines (`config::adblock_filters`), deduplicated.
    fn effective_adblock(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Ok(rules) = self.store.ad_rules_all() {
            for (_, rule) in rules {
                if rule.enabled != 0 && !out.contains(&rule.filter) {
                    out.push(rule.filter);
                }
            }
        }
        for filter in crate::config::adblock_filters() {
            if !out.contains(&filter) {
                out.push(filter);
            }
        }
        out
    }

    /// The browser process compiles the ad-filter set in memory and cancels matching requests: a
    /// write to ns 10 is pushed to every window so the next request sees it without a reload.
    fn publish_adblock(&self) {
        let Some(inventory) = self.inventory.as_ref() else {
            return;
        };
        let frame =
            json!({ "verb": "/adblock_changed", "rules": self.effective_adblock() }).to_string();
        inventory.broadcast(&frame);
    }

    /// Attach the window inventory. Called once, by whichever process has windows: `run` fills it from
    /// registrations on the socket, `window` with the strips this process owns.
    pub fn with_inventory(mut self, inventory: Arc<Inventory>) -> Self {
        self.inventory = Some(inventory);
        self
    }

    /// Record the endpoint the daemon actually bound. `/exec_js` and shared-profile captures need to
    /// find the browser process's control socket next to it, even when `--socket` beat the config.
    pub fn with_socket(mut self, socket: std::path::PathBuf) -> Self {
        self.daemon_socket = Some(socket);
        self
    }

    /// The inventory, or the honest refusal: a verb that needs a window cannot work without one.
    fn windows(&self) -> Result<&Arc<Inventory>, String> {
        self.inventory.as_ref().ok_or_else(|| {
            "no window inventory: this process has no windows (start `skiffd window`)".to_string()
        })
    }

    /// Dispatch one request. A malformed request is an answer too, never a transport failure.
    pub fn dispatch(&mut self, request: &str) -> String {
        let answer = match serde_json::from_str::<Value>(request) {
            Ok(req) => {
                let answer = self.answer(&req);
                self.publish_delta();
                answer
            }
            Err(e) => json!({ "ok": false, "err": format!("bad request: {e}") }),
        };
        answer.to_string()
    }

    /// Turn this write's touched rows into one delta frame and hand it to every console window.
    ///
    /// Reads drain an empty set and send nothing. The frame travels the window lease the daemon
    /// already keeps (`/delta`), so the console patches the rows that moved instead of re-reading
    /// the whole list (`Initialize + Update`); the panel's own write answer is not the carrier
    /// because writes also arrive from the browser process and the CLI, and all of them must reach
    /// the console.
    fn publish_delta(&mut self) {
        let Some(inventory) = self.inventory.clone() else {
            // No windows in this process: drain so the next frame in a windowed process starts clean.
            let _ = self.store.take_touched();
            return;
        };
        let exclude = self.exclusions();
        match crate::delta::build(&mut self.store, &exclude) {
            Ok(delta) if !delta.is_empty() => {
                let frame = json!({ "verb": "/delta", "delta": delta.to_json() }).to_string();
                inventory.broadcast_console(&frame);
            }
            Ok(_) => {}
            Err(e) => eprintln!("delta: {e}"),
        }
    }

    fn answer(&mut self, req: &Value) -> Value {
        let verb = req.get("verb").and_then(Value::as_str).unwrap_or("");
        let out = match verb {
            "status" => self.status(),
            "pages" => self.pages(limit(req)),
            // The console's boot read: the merged config, already flattened (config.kdl's
            // `console { bg }` arrives as `consoleBg`, which is what the panel's `Cfg` names).
            "/config" => Ok(json!({ "config": self.config_for_browser() })),
            "/forest" => self.forest(),
            "/ctx_pages" => self.ctx_pages(req),
            // The console's write verbs. Shapes are mudrad's, store calls are the same; what is gone is
            // the fan-out that used to follow a write (a notify to the runtime, hook re-injection into
            // live pages) — skiff has no runtime to notify yet, and a hook reaches a page when the page
            // loads (P4).
            "/ctx_set" => self.ctx_set(req),
            "/create_tag" => self.create_tag(req),
            "/tag_rename" => self.tag_rename(req),
            "/tag_delete" => self.tag_delete(req),
            "/tag_move" => self.tag_move(req),
            "/modifier_set" => self.modifier_set(req),
            "/modifier_delete" => self.modifier_delete(req),
            "/profile_set" => self.profile_set(req),
            "/profile_delete" => self.profile_delete(req),
            "/proxy_set" => self.proxy_set(req),
            "/proxy_delete" => self.proxy_delete(req),
            "/hook_set" => self.hook_set(req),
            "/hook_delete" => self.hook_delete(req),
            "/extract_rule_set" => self.extract_rule_set(req),
            "/extract_rule_del" => self.extract_rule_del(req),
            "/setting_set" => self.setting_set(req),
            "/setting_reset" => self.setting_reset(req),
            "/config_export" => self.config_export(),
            "/config_import" => self.config_import(req),
            "/adblock_set" => self.adblock_set(req),
            "/adblock_delete" => self.adblock_delete(req),
            // The page's own writes. The store-side half is here; the window half goes through the
            // inventory (`/focus_page`, `/reopen`), which is the only side that can reach a browser.
            "/set_tags" => self.set_tags(req),
            "/set_state" => self.set_state(req),
            "/set_pin" => self.set_pin(req),
            "/set_rank" => self.set_rank(req),
            "/set_comment" => self.set_comment(req),
            "/set_progress" => self.set_progress(req),
            "/bookmark" => self.bookmark(req),
            "/page_get" => self.page_get(req),
            "/page_for_url" => self.page_for_url(req),
            "/page_close_family" => self.page_close_family(req),
            "/dedupe_urls" => self.dedupe_urls(req),
            "/mark_done" => self.mark_done(req),
            "/brief_done" => self.brief_done(req),
            "/delete" => self.delete_page(req),
            "/close" => self.close_page(req),
            // A row is a click: raise the window that holds it, or make a window that will. Same shape
            // whoever asks (the console, the CLI), because both carriers end here.
            "/focus_page" => self.focus_page(req),
            "/reopen" => self.reopen(req),
            "/open" => self.open(req),
            "/console_view" => self.console_view(req),
            // Hover fallback: make the page's thumbnail once and answer it inline.
            "/shot" => self.shot(req),
            // Read-only derived-artifact lookups for the rail: the sidecar palette and the thumbnail
            // if it has already been captured. Neither starts a render.
            "/page_palette" => self.page_palette(req),
            "/thumb" => self.thumb(req),
            // Captured page files (`<data>/pages/<id>/`): is there an index.md for this page/url,
            // store the markdown the hidden collector extracted, and copy md+assets to a chosen dir.
            "/page_md_info" => self.page_md_info(req),
            "/page_md_capture" => self.page_md_capture(req),
            "/page_md_save_as" => self.page_md_save_as(req),
            // Capture workers report artifact completion over the socket (thumbnail / markdown).
            "/page_event" => self.page_event(req),
            // What the daemon can reach right now: the registrations the two verbs above route over.
            "/windows" => self.list_windows(),
            // What a browser process comes up with when nobody names a page: the pages the last session
            // left open — the store's open rows merged with the set the browser process held. The browser
            // reaches the store only through this socket (ADR-0002), so the answer has to exist here
            // rather than in the window.
            "/session" => self.session(),
            // And the other half of the same fact: a browser process saying what it holds, whenever that
            // changes. This is the store's only slot for the session, and this process is its only writer.
            "/session_hold" => self.session_hold(req),
            // The other surfaces' reads: the log, the hook list, the ad filters, the extraction table,
            // the config keys. Same shapes mudrad answered with, which is why those views never changed.
            "/events" => self.events(req),
            "/modifier_list" => self.modifier_list(),
            "/profile_list" => self.profile_list(),
            "/proxy_list" => self.proxy_list(),
            "/hook_list" => self.hook_list(),
            "/adblock_list" => self.adblock_list(),
            "/keymap" => self.keymap(),
            "/extract_rule_ls" => self.extract_rule_ls(),
            // The page's text, on its way to a file. The page walked its own DOM; this side decides where
            // the document lands and what its head says (ADR-0007: no rendering needed for text).
            "/export_md" => self.export_md(req),
            // The rules for one url: the page cannot read the store, and only the page can walk the DOM.
            "/extract_for" => self.extract_for(req),
            // File a link without opening it: a row now, a picture from a child process.
            "/collect" => self.collect_link(req),
            "/brief" => self.brief(req),
            "/feed_add" => self.feed_add(req),
            "/feed_refresh" => self.feed_refresh(req),
            "/feed_list" => self.feed_list(),
            "/feed_view" => self.feed_view(req),
            "/setting_ls" => self.setting_ls(),
            // What the browser process reports about the pages it is showing. These travel on the same
            // channel as the console's verbs because the browser is one of this store's writers: a page
            // it shows is a row here, or the console is describing a browser nobody is running.
            "/page_open" => self.page_open(req),
            "/page_title" => self.page_title(req),
            "/page_close" => self.page_close(req),
            // Store maintenance: reclaim the bytes deletes and overwrites left in the LSM, and
            // re-derive any stale face (the index faces are rebuilt on open as well). Run on the
            // one writer, so nothing reads a half-built face while it runs.
            "/compact" => self.compact(),
            other => return json!({ "ok": false, "err": format!("unknown verb {other:?}") }),
        };
        match out {
            Ok(mut value) => {
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("ok".to_string(), json!(true));
                }
                value
            }
            Err(e) => json!({ "ok": false, "err": e }),
        }
    }

    fn status(&self) -> Result<Value, String> {
        let live = self.store.live_pages().map_err(err)?;
        Ok(json!({
            "open_pages": live.len(),
            "ctx": ctx_name(&self.store)?,
            "pid": std::process::id(),
            "exe": std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }))
    }

    /// The pages a session left open: the store's open rows merged with the set the browser process held.
    ///
    /// This is what a browser process asks when it comes up with no address — it does not read the store
    /// (ADR-0002), and the answer becomes one window's tabs in the order they were made, so the strip comes
    /// back the way it was built.
    ///
    /// Two facts in one answer, and the second is why `closed_at == 0` alone is not it: closing a window
    /// closes every row it held, so a clean quit answered *nothing* and every start fell back to the index.
    /// The hold (state slot `SESSION`) is the browser process's account of what was on screen — the same
    /// fact, told by the side that has it — and it is written while the process runs, so it outlives both
    /// the rows and the window. The hold is the spine when it says anything (its order is the strip's
    /// order); open rows it does not name follow in opened order — a page filed by `save`, or one a
    /// process that crashed never got to report.
    fn session(&self) -> Result<Value, String> {
        let open: Vec<(u64, u64, String, String)> = self
            .store
            .live_pages()
            .map_err(err)?
            .into_iter()
            .filter(|(_, p)| p.closed_at == 0 && is_restorable_url(&p.url))
            .map(|(k, p)| (p.opened_at, k.id, p.url, p.title))
            .collect();
        let held = self.held_windows()?;
        let page_json = |id: u64, url: &str, title: &str| -> Value {
            // A row that is still open knows the title it was given (the page's own
            // `on_title_change`), and the instant it opened; the hold is what says the page was on
            // screen, not what it was called.
            let row = open.iter().find(|(_, open_id, ..)| *open_id == id);
            let opened = row.map(|(opened, ..)| *opened).unwrap_or(0);
            let title = match row {
                Some((_, _, _, title)) if !title.is_empty() => title.clone(),
                _ => title.to_string(),
            };
            json!({ "id": id, "url": url, "title": title, "opened_at": opened })
        };
        // Every page the hold names, in the windows it names them in: the browser process restores
        // window instances from this, one strip per window instance.
        let held_ids: Vec<u64> = held
            .iter()
            .flat_map(|w| w.tabs.iter().map(|t| t.id))
            .collect();
        let mut windows: Vec<Value> = held
            .iter()
            .map(|w| {
                let tabs: Vec<Value> = w
                    .tabs
                    .iter()
                    .map(|t| page_json(t.id, &t.url, &t.title))
                    .collect();
                json!({ "instance": w.instance, "console": w.console, "tabs": tabs })
            })
            .collect();
        let mut rest: Vec<&(u64, u64, String, String)> = open
            .iter()
            .filter(|(_, id, ..)| !held_ids.contains(id))
            .collect();
        // Opened order, not id order: a session comes back the way it was made, and a strip is a sequence.
        rest.sort_by_key(|(opened, ..)| *opened);
        let extra: Vec<Value> = rest
            .iter()
            .map(|(_, id, url, title)| page_json(*id, url, title))
            .collect();
        if !extra.is_empty() {
            match windows
                .iter_mut()
                .find(|w| w.get("instance").and_then(Value::as_u64) == Some(0))
            {
                Some(main) => {
                    if let Some(tabs) = main.get_mut("tabs").and_then(Value::as_array_mut) {
                        tabs.extend(extra.iter().cloned());
                    }
                }
                None => windows.insert(0, json!({ "instance": 0, "console": true, "tabs": extra })),
            }
        }
        // The flat list stays for callers that only want every page in order (the index's open rows);
        // it is the windows flattened.
        let mut pages: Vec<Value> = Vec::new();
        for w in &windows {
            if let Some(tabs) = w.get("tabs").and_then(Value::as_array) {
                pages.extend(tabs.iter().cloned());
            }
        }
        Ok(json!({ "pages": pages, "windows": windows }))
    }

    /// Write down what a browser process says it is showing. The one writer of the one slot.
    ///
    /// What cannot be restored is dropped here rather than at the restore: a row id is what revives a page
    /// (`/reopen`'s mechanism), and an address that is not http is not one a reader went to (`skiff://` is
    /// chrome, `about:blank` is nothing). One record per window instance: its number, whether it holds
    /// a console tab, its pages in strip order. An empty list is written as an empty list — a session
    /// that ended with nothing on screen must not be quietly replaced by the one before it.
    fn session_hold(&mut self, req: &Value) -> Result<Value, String> {
        let windows: Vec<HeldWindow> = req
            .get("windows")
            .and_then(Value::as_array)
            .map(|windows| windows.iter().filter_map(held_window).collect())
            .unwrap_or_default();
        // Back-compat: a flat `pages` list is one main window.
        let windows = if windows.is_empty() {
            let tabs: Vec<HeldPage> = req
                .get("pages")
                .and_then(Value::as_array)
                .map(|pages| pages.iter().filter_map(held_page).collect())
                .unwrap_or_default();
            if tabs.is_empty() {
                Vec::new()
            } else {
                vec![HeldWindow {
                    instance: 0,
                    console: true,
                    tabs,
                }]
            }
        } else {
            windows
        };
        let count: usize = windows.iter().map(|w| w.tabs.len()).sum();
        self.write_held(&windows)?;
        Ok(json!({ "held": count, "windows": windows.len() }))
    }

    /// The windows in the session slot; empty when there are none (and when the slot cannot be read,
    /// which opens the index rather than refusing to start).
    fn held_windows(&self) -> Result<Vec<HeldWindow>, String> {
        let text = self
            .store
            .state_text(skiff_store::state::SESSION)
            .map_err(err)?;
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Ok(Vec::new());
        };
        let windows: Vec<HeldWindow> = value
            .get("windows")
            .and_then(Value::as_array)
            .map(|windows| windows.iter().filter_map(held_window).collect())
            .unwrap_or_default();
        if !windows.is_empty() {
            return Ok(windows);
        }
        // Older slot shape: a flat page list becomes one main window.
        let tabs: Vec<HeldPage> = value
            .get("pages")
            .and_then(Value::as_array)
            .map(|pages| pages.iter().filter_map(held_page).collect())
            .unwrap_or_default();
        if tabs.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![HeldWindow {
                instance: 0,
                console: true,
                tabs,
            }])
        }
    }

    fn write_held(&mut self, windows: &[HeldWindow]) -> Result<(), String> {
        let rows: Vec<Value> = windows.iter().map(held_window_json).collect();
        let body = json!({ "windows": rows }).to_string();
        self.store
            .put_state_text(skiff_store::state::SESSION, &body)
            .map_err(err)
    }

    /// A page left the session by name: the console's ⨯ or `/close`, which is the same intent as `z` in a
    /// window (`/close` has no window half yet). Without this the page would come back on the next start —
    /// the hold is the one place that knows it was on screen.
    fn forget_held(&mut self, page_id: u64) -> Result<(), String> {
        let windows = self.held_windows()?;
        if !windows
            .iter()
            .any(|w| w.tabs.iter().any(|page| page.id == page_id))
        {
            return Ok(());
        }
        let kept: Vec<HeldWindow> = windows
            .into_iter()
            .filter_map(|mut w| {
                w.tabs.retain(|page| page.id != page_id);
                if w.tabs.is_empty() { None } else { Some(w) }
            })
            .collect();
        self.write_held(&kept)
    }

    fn pages(&self, limit: usize) -> Result<Value, String> {
        let live = self.store.live_pages().map_err(err)?;
        let rows: Vec<Value> = live
            .iter()
            .take(limit)
            .map(|(k, p)| json!({ "id": k.id, "title": p.title, "url": p.url }))
            .collect();
        Ok(json!({ "pages": rows }))
    }

    /// The tag forest plus the context list and the current context in one round trip: the console's
    /// header needs all three, and three separate reads would let them disagree.
    fn forest(&self) -> Result<Value, String> {
        let (rows, by_parent) = forest_rows(&self.store)?;
        let roots: Vec<Value> = rows
            .iter()
            .enumerate()
            .filter(|(_, (_, t))| t.parent_id == -1)
            .map(|(i, _)| build_root(&rows, &by_parent, i))
            .collect();
        // situations in id order; the current one resolves the way the console's default does
        let contexts: Vec<String> = rows
            .iter()
            .position(|(_, t)| t.parent_id == -1 && t.name == "situation")
            .and_then(|i| {
                by_parent
                    .get(&(rows[i].0.id as i64))
                    .map(|kids| kids.iter().map(|&k| rows[k].1.name.clone()).collect())
            })
            .unwrap_or_default();
        Ok(json!({
            "forest": roots,
            "contexts": contexts,
            "current": ctx_name(&self.store)?,
        }))
    }

    /// Every undeleted page of every instance, closed ones included (the console strikes them through
    /// and offers ↻/🗑). A non-empty `q` filters by title (`pages_by_title`): the server returns only
    /// rows whose title contains the query's tokens.
    /// An absent `ctx` means every instance — the list is history, and closing the last window must not
    /// blank it.
    fn ctx_pages(&self, req: &Value) -> Result<Value, String> {
        let ctx = req
            .get("ctx")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        let q = req
            .get("q")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let keep: Option<std::collections::HashSet<u64>> = if q.is_empty() {
            None
        } else {
            Some(
                self.store
                    .pages_by_title(&q)
                    .map_err(err)?
                    .into_iter()
                    .map(|(k, _)| k.id)
                    .collect(),
            )
        };

        let insts = match &ctx {
            Some(c) => self.store.instance_by_profile(c).map_err(err)?,
            None => all_instances(&self.store)?,
        };

        // Resolved once per call, not per row: a config parse per page was this read's whole cost.
        let exclude = self.exclusions();

        // Both joins run once per request: every index probe pays the engine's iterator setup, so a
        // probe per page turns this read quadratic in the archive.
        let mut by_inst: std::collections::HashMap<u32, Vec<(PageKey, Page)>> =
            std::collections::HashMap::new();
        for (k, p) in self.store.live_pages().map_err(err)? {
            by_inst.entry(p.instance_id).or_default().push((k, p));
        }
        let tags = self.store.tags_of_all_pages().map_err(err)?;
        let states = self.store.page_states().map_err(err)?;
        let feed_ids: std::collections::HashSet<u64> = self
            .store
            .feeds_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, _)| k.page)
            .collect();

        let mut out = Vec::new();
        // Rows this answer leaves out, counted rather than dropped silently: the console shows a total,
        // and a total that cannot be reconciled with storage is a number nobody can check.
        let mut hidden = 0u32;
        for (ik, inst) in insts {
            let mut pages = by_inst.remove(&ik.id).unwrap_or_default();
            pages.sort_by_key(|(_, p)| p.position);
            let before = pages.len();
            pages.retain(|(_, p)| !hidden_in(&exclude, &p.url));
            hidden += (before - pages.len()) as u32;
            for (pk, p) in pages {
                // a committed query narrows the list on purpose — it is visible in the box
                if keep.as_ref().is_some_and(|k| !k.contains(&pk.id)) {
                    continue;
                }
                let tag_ids = tags.get(&pk.id).cloned().unwrap_or_default();
                let state = states.get(&pk.id).cloned().unwrap_or_default();
                let kind = if feed_ids.contains(&pk.id) {
                    "rss"
                } else {
                    "web"
                };
                out.push(page_row(pk, &p, &inst, tag_ids, &state, kind));
            }
        }
        Ok(json!({ "pages": out, "hidden": hidden }))
    }

    /// Built-ins plus `pages.exclude` from the merged config.
    fn exclusions(&self) -> Vec<String> {
        let mut out: Vec<String> = BUILTIN_EXCLUSIONS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        if let Some(list) = self
            .config
            .get("pages")
            .and_then(|p| p.get("exclude"))
            .and_then(Value::as_array)
        {
            out.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_string));
        }
        out
    }
}

fn limit(req: &Value) -> usize {
    req.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize
}

/// One page of a session hold: the row that revives it, and what to say about it when the row is closed.
struct HeldPage {
    id: u64,
    url: String,
    title: String,
}

/// One window instance's session hold: its number (`0` = main, `N` = sidecar N), whether it held a
/// console tab, and its pages in strip order.
struct HeldWindow {
    instance: u32,
    console: bool,
    tabs: Vec<HeldPage>,
}

/// A hold window entry: its instance number and its usable tabs.
fn held_window(value: &Value) -> Option<HeldWindow> {
    let instance = value.get("instance").and_then(Value::as_u64).unwrap_or(0) as u32;
    let console = value
        .get("console")
        .and_then(Value::as_bool)
        .unwrap_or(instance == 0);
    let tabs: Vec<HeldPage> = value
        .get("tabs")
        .and_then(Value::as_array)
        .map(|tabs| tabs.iter().filter_map(held_page).collect())
        .unwrap_or_default();
    if tabs.is_empty() && instance != 0 {
        return None;
    }
    Some(HeldWindow {
        instance,
        console,
        tabs,
    })
}

fn held_window_json(window: &HeldWindow) -> Value {
    json!({
        "instance": window.instance,
        "console": window.console,
        "tabs": window.tabs.iter().map(held_json).collect::<Vec<Value>>(),
    })
}

/// A hold entry, if it is something a restore can use: a row id and an http address.
///
/// The filter is not decoration: `/session`'s answer becomes a window's tabs, and a tab with no row would
/// be a second row for the same address, while a `skiff://` tab would be chrome restored as content.
fn is_restorable_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")
}

/// The document url without its fragment (the address a root row and its views share).
///
/// `is_document_url` (the document suffix rule) lives in `skiff_store` next to the rows it
/// classifies, so the store and this dispatcher read the same rule.
/// The best title a document url offers before the reader reports one: its file name.
fn doc_title(url: &str) -> String {
    let base = url_base(url);
    let path = base.split('?').next().unwrap_or(base);
    let last = path.rsplit('/').next().unwrap_or(path);
    if last.is_empty() {
        base.to_string()
    } else {
        last.to_string()
    }
}

/// Whether `row` is a document's root row: a document url with no parent and no browser target.
/// The root is the book's single index entry (ADR-0012); its view rows carry a browser target and
/// its chapter rows carry a parent.
fn is_doc_root(row: &Page) -> bool {
    row.parent_id == 0 && row.target_id.is_empty() && is_document_url(&row.url)
}

fn held_page(value: &Value) -> Option<HeldPage> {
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id != 0)?;
    let url = value.get("url").and_then(Value::as_str)?.trim();
    if !is_restorable_url(url) {
        return None;
    }
    Some(HeldPage {
        id,
        url: url.to_string(),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

fn held_json(page: &HeldPage) -> Value {
    json!({ "id": page.id, "url": page.url, "title": page.title })
}

/// The current context's name. An empty slot is the initial state, and the initial state has a name.
///
/// The slot is `state::CURRENT_CONTEXT` — the ONE slot `set_context` writes. Reading a literal `0`
/// answered the initial state for ever: every switch wrote slot 1, so `/forest`'s `current` and the
/// ctx `save` files a link under could not move off the default.
pub fn ctx_name(store: &SkiffStore) -> Result<String, String> {
    let ctx = store
        .state_text(skiff_store::state::CURRENT_CONTEXT)
        .map_err(err)?;
    Ok(if ctx.is_empty() {
        "inbox".to_string()
    } else {
        ctx
    })
}

/// One live tag row per tag, in id order, plus parent → row indexes. Rows stay id-ordered (the tree's
/// own `tag_children` sorts by rank and is deliberately not used: the console re-derives what it shows).
pub(crate) type ForestRows = Vec<(skiff_store::TagKey, skiff_store::Tag)>;
pub(crate) type KidMap = std::collections::HashMap<i64, Vec<usize>>;

pub(crate) fn forest_rows(store: &SkiffStore) -> Result<(ForestRows, KidMap), String> {
    // One pass over the by_parent index: every tag is an entry under some parent. This replaces
    // the all_keys + get_row loop one-for-one — measured the same (~70 ms debug on a 66-tag table,
    // 52 of them soft-deleted): the Row part of a scan still does a point read per entry, so the
    // index scan removes the sort, not the per-row fetch. A moved tag can leave an entry under
    // its old parent, and the row is the truth: dedupe by id and keep the row's own `parent_id`.
    let mut seen = std::collections::HashSet::new();
    let mut rows: ForestRows = Vec::new();
    for (_key, pk, row) in store
        .tags
        .scan::<skiff_store::ByTagParent>(&[])
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?
    {
        let Some(t) = row else { continue };
        if t.deleted == 0 && seen.insert(pk.decoded.id) {
            rows.push((pk.decoded, t));
        }
    }
    rows.sort_by_key(|(k, _)| k.id);
    let mut by_parent: KidMap = std::collections::HashMap::new();
    for (i, (_, t)) in rows.iter().enumerate() {
        if t.parent_id != -1 {
            by_parent.entry(t.parent_id as i64).or_default().push(i);
        }
    }
    Ok((rows, by_parent))
}

/// One non-root node: `path` is `prefix::name`, and rank 0 marshals as null — the console tells a plain
/// tag from a ranked one on exactly that.
fn build_kid(rows: &ForestRows, by_parent: &KidMap, i: usize, prefix: &str) -> Value {
    let (k, t) = &rows[i];
    let path = format!("{prefix}::{}", t.name);
    let children: Vec<Value> = by_parent
        .get(&(k.id as i64))
        .map(|kids| {
            kids.iter()
                .map(|&c| build_kid(rows, by_parent, c, &path))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "id": k.id, "name": t.name, "alias": t.alias, "path": path,
        "rank": if t.rank == 0 { Value::Null } else { json!(t.rank) },
        "isolated": t.isolated == 1, "required": t.required == 1,
        "children": children,
    })
}

/// One root node — the wrapper `/forest` lists.
pub(crate) fn build_root(rows: &ForestRows, by_parent: &KidMap, i: usize) -> Value {
    let (k, t) = &rows[i];
    let children: Vec<Value> = by_parent
        .get(&(k.id as i64))
        .map(|kids| {
            kids.iter()
                .map(|&c| build_kid(rows, by_parent, c, &t.name))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "id": k.id, "name": t.name, "alias": t.alias, "root": true,
        "rank_axis": tag_forest::root_axis(&t.name),
        "children": children,
    })
}

fn all_instances(
    store: &SkiffStore,
) -> Result<Vec<(skiff_store::InstanceKey, skiff_store::Instance)>, String> {
    let mut out = Vec::new();
    for k in skiff_store::all_keys(&store.instances).map_err(err)? {
        if let Some(i) = store.instances.get_row(&k).map_err(err)? {
            out.push((k, i));
        }
    }
    Ok(out)
}

/// Is `url` under one of the exclusion prefixes?
pub(crate) fn hidden_in<S: AsRef<str>>(exclude: &[S], url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    exclude.iter().any(|p| {
        let p = p.as_ref().trim().to_ascii_lowercase();
        !p.is_empty() && u.starts_with(&p)
    })
}

/// The console's row. `title` falls back to the host: a page with no title is still recognisable by
/// where it points, and an empty row is not.
pub(crate) fn page_row(
    pk: PageKey,
    p: &Page,
    inst: &skiff_store::Instance,
    tag_ids: Vec<u32>,
    state: &skiff_store::PageStateBlob,
    kind: &str,
) -> Value {
    json!({
        "id": pk.id,
        "url": p.url,
        "title": if p.title.is_empty() { host_of(&p.url) } else { p.title.clone() },
        "kind": kind,
        "position": p.position,
        "tag_ids": tag_ids,
        "target_id": p.target_id,
        "parent_id": p.parent_id,
        "opened_at": p.opened_at,
        "importance": state.importance,
        "urgency": state.urgency,
        "aversion": state.aversion,
        "read": state.read(),
        "done_at": state.done,
        "pinned": state.is_pinned(),
        "pin_at": state.pinned,
        "comment": state.comment,
        "progress": state.progress,
        "percent": state.percent,
        "opens": state.opens.count(),
        "opens_at": state.opens.to_millis(),
        "last_open": state.opens.last().unwrap_or(0),
        "closed": p.closed_at != 0,
        "port": inst.port,
        "ctx": inst.profile,
    })
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ================= writes =================
//
// One theme: the console edits the store directly, because in this process there is no other copy of
// it. Nothing here notifies a listener — the console re-reads the face it is on after
// a write (`post` in the panel), and a read from the store is cheap next to a frame protocol nobody has
// built yet.

impl Verbs {
    // --- tags: the tree's own edit surface (create / rename / delete / drag) ---

    fn ctx_set(&mut self, req: &Value) -> Result<Value, String> {
        let ctx = req
            .get("ctx")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or("/ctx_set needs a ctx")?;
        let switched = self.store.set_context(ctx).map_err(err)?;
        if !switched {
            return Err(format!(
                "no situation leaf named {ctx:?} (use `skiffd ctx` to list them)"
            ));
        }
        Ok(json!({ "ctx": ctx }))
    }

    /// One more browser-side verb the daemon can route: switching the console tab's surface.
    /// The console lives in the browser process, so the daemon delivers an ordinary frame to the
    /// console window (the same path `/focus_page` and `/open` use) and answers once it is written.
    fn console_view(&mut self, req: &Value) -> Result<Value, String> {
        let view = req
            .get("view")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or("/console_view needs a view")?;
        let inventory = self.windows()?;
        let windows = inventory.windows();
        let target = windows
            .iter()
            .find(|w| w.console)
            .or_else(|| windows.first())
            .ok_or("no window is registered: open a window first")?;
        let frame = json!({ "verb": "/console_view", "view": view });
        inventory
            .deliver(&target.id, &frame.to_string())
            .map_err(|e| format!("window {}: {e}", target.id))?;
        Ok(json!({ "view": view, "window": target.id }))
    }

    /// `parent_id: -1` means "a root": the store says "no parent" with an id nothing else has.
    fn create_tag(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("tag name required".into());
        }
        let parent = req.get("parent_id").and_then(Value::as_i64).unwrap_or(-1) as i32;
        let (key, created) = self.store.create_tag(parent, name).map_err(err)?;
        Ok(json!({ "tag_id": key.id, "created": created }))
    }

    fn tag_rename(&mut self, req: &Value) -> Result<Value, String> {
        let id = req
            .get("tag_id")
            .and_then(Value::as_u64)
            .ok_or("tag_id required")? as u32;
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .ok_or("name required")?;
        self.store
            .tag_rename(&skiff_store::TagKey { id }, name)
            .map_err(err)?;
        Ok(json!({ "tag_id": id, "name": name }))
    }

    fn tag_delete(&mut self, req: &Value) -> Result<Value, String> {
        let id = req
            .get("tag_id")
            .and_then(Value::as_u64)
            .ok_or("tag_id required")? as u32;
        self.store
            .tag_delete(&skiff_store::TagKey { id })
            .map_err(err)?;
        Ok(json!({ "tag_id": id }))
    }

    fn tag_move(&mut self, req: &Value) -> Result<Value, String> {
        let id = req
            .get("tag_id")
            .and_then(Value::as_u64)
            .ok_or("tag_id required")? as u32;
        let parent = req
            .get("parent_id")
            .and_then(Value::as_i64)
            .ok_or("parent_id required")? as i32;
        self.store
            .tag_move(&skiff_store::TagKey { id }, parent)
            .map_err(err)?;
        Ok(json!({ "tag_id": id, "parent_id": parent }))
    }

    // --- modifiers (SCHEMA ns 9): absent fields keep what is stored, so a code-only edit
    // cannot quietly reset the rule ---

    fn rule_from_req(
        req: &Value,
        existing: Option<&str>,
    ) -> Result<(crate::rules::MatchRule, String), String> {
        let mut rule = match existing {
            Some(text) => crate::rules::MatchRule::parse(text)?,
            None => crate::rules::MatchRule::default(),
        };
        for (field, slot) in [
            ("domain", &mut rule.domain),
            ("selector", &mut rule.selector),
            ("text", &mut rule.text),
        ] {
            match req.get(field) {
                None => {}
                Some(Value::Null) => slot.clear(),
                Some(Value::String(v)) => *slot = v.clone(),
                Some(_) => return Err(format!("{field} must be a string")),
            }
        }
        rule.validate()?;
        let json = rule.to_json();
        Ok((rule, json))
    }

    fn modifier_set(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("modifier name required".into());
        }
        let existing = self
            .store
            .modifier_by_name(name)
            .map_err(err)?
            .map(|(_, m)| m);
        let code = req
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|m| m.code.clone()))
            .unwrap_or_default();
        if code.trim().is_empty() {
            return Err("modifier code required".into());
        }
        let (rule, matches) =
            Self::rule_from_req(req, existing.as_ref().map(|m| m.matches.as_str()))?;
        let enabled = match req.get("enabled").and_then(Value::as_u64) {
            Some(v) => v.min(1) as u8,
            None => existing.as_ref().map(|m| m.enabled).unwrap_or(1),
        };
        let (id, created) = self
            .store
            .modifier_upsert(name, &matches, &code, enabled, now_ms())
            .map_err(err)?;
        Ok(json!({
            "id": id, "created": created, "enabled": enabled,
            "domain": rule.domain, "selector": rule.selector, "text": rule.text,
        }))
    }

    fn modifier_delete(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("modifier name required".into());
        }
        let deleted = self.store.modifier_delete_by_name(name).map_err(err)?;
        Ok(json!({ "deleted": deleted, "name": name }))
    }

    // --- page profiles (SCHEMA ns 19): reader format rules by page/domain ---

    fn profile_set(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("profile name required".into());
        }
        let existing = self
            .store
            .profile_by_name(name)
            .map_err(err)?
            .map(|(_, p)| p);
        let parsed = existing
            .as_ref()
            .map(|p| crate::rules::parse_profile_matches(&p.matches).unwrap_or_default())
            .unwrap_or_default();
        let mut rule = parsed.rule.clone();
        for (field, slot) in [
            ("domain", &mut rule.domain),
            ("selector", &mut rule.selector),
            ("text", &mut rule.text),
        ] {
            match req.get(field) {
                None => {}
                Some(Value::Null) => slot.clear(),
                Some(Value::String(v)) => *slot = v.clone(),
                Some(_) => return Err(format!("{field} must be a string")),
            }
        }
        rule.validate()?;
        let theme_raw = match req.get("theme") {
            Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err("theme must be a string".into()),
            None => existing.as_ref().map(|p| p.theme.as_str()).unwrap_or(""),
        };
        let theme = crate::rules::profile_theme(theme_raw)?;
        let style_raw = match req.get("style") {
            Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err("style must be a string".into()),
            None => existing.as_ref().map(|p| p.style.as_str()).unwrap_or(""),
        };
        let style = crate::rules::profile_style(style_raw)?;
        let font_size = match req.get("font_size") {
            Some(Value::Null) => 0,
            Some(v) => v
                .as_u64()
                .ok_or("font_size must be a non-negative integer")?,
            None => existing.as_ref().map(|p| p.font_size).unwrap_or(0),
        };
        if font_size > 48 {
            return Err("font_size must be 0 (inherit) or at most 48".into());
        }
        let margin = match req.get("margin") {
            Some(Value::Null) => 0,
            Some(v) => v.as_u64().ok_or("margin must be a non-negative integer")?,
            None => parsed.margin,
        };
        if margin > 480 {
            return Err("margin must be 0 (built-in gutter) or at most 480 px".into());
        }
        let generate_md = match req.get("generate_md") {
            Some(Value::Bool(b)) => u8::from(*b),
            Some(Value::Number(n)) => n.as_u64().map(|v| v.min(1) as u8).unwrap_or(0),
            None => parsed.generate_md,
            Some(_) => return Err("generate_md must be a bool".into()),
        };
        let enabled = match req.get("enabled") {
            Some(Value::Bool(b)) => u8::from(*b),
            Some(Value::Number(n)) => n.as_u64().map(|v| v.min(1) as u8).unwrap_or(1),
            None => existing.as_ref().map(|p| p.enabled).unwrap_or(1),
            Some(_) => return Err("enabled must be a bool".into()),
        };
        let matches = crate::rules::profile_matches_json(&rule, margin, generate_md);
        let (id, created) = self
            .store
            .profile_upsert(name, &matches, theme, style, font_size, enabled, now_ms())
            .map_err(err)?;
        Ok(json!({
            "id": id, "created": created, "name": name,
            "domain": rule.domain, "selector": rule.selector, "text": rule.text,
            "theme": theme, "style": style, "font_size": font_size, "margin": margin,
            "generate_md": generate_md, "enabled": enabled,
        }))
    }

    fn profile_delete(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("profile name required".into());
        }
        let deleted = self.store.profile_delete_by_name(name).map_err(err)?;
        Ok(json!({ "deleted": deleted, "name": name }))
    }

    // --- proxy rules (ns 20): per-domain proxy selection -------------------

    fn proxy_set(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("proxy rule name required".into());
        }
        let existing = self
            .store
            .proxy_rule_by_name(name)
            .map_err(err)?
            .map(|(_, r)| r);
        let domain_raw = match req.get("domain") {
            Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err("domain must be a string".into()),
            None => existing.as_ref().map(|r| r.domain.as_str()).unwrap_or("*"),
        };
        let domain = crate::rules::validate_proxy_domain(domain_raw)?;
        let proxy_raw = match req.get("proxy") {
            Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err("proxy must be a string".into()),
            None => existing.as_ref().map(|r| r.proxy.as_str()).unwrap_or(""),
        };
        let proxy = crate::rules::validate_proxy(proxy_raw)?;
        let enabled = match req.get("enabled") {
            Some(Value::Bool(b)) => u8::from(*b),
            Some(Value::Number(n)) => n.as_u64().map(|v| v.min(1) as u8).unwrap_or(1),
            None => existing.as_ref().map(|r| r.enabled).unwrap_or(1),
            Some(_) => return Err("enabled must be a bool".into()),
        };
        let (id, created) = self
            .store
            .proxy_rule_upsert(name, &domain, &proxy, enabled, now_ms())
            .map_err(err)?;
        self.publish_config();
        Ok(json!({
            "id": id, "created": created, "name": name,
            "domain": domain, "proxy": proxy, "enabled": enabled,
        }))
    }

    fn proxy_delete(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("proxy rule name required".into());
        }
        let deleted = self.store.proxy_rule_delete_by_name(name).map_err(err)?;
        self.publish_config();
        Ok(json!({ "deleted": deleted, "name": name }))
    }

    // --- hooks (SCHEMA ns 18): external-extension declarations (the old config.kdl `extensions { }`) ---

    fn hook_set(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("hook name required".into());
        }
        let existing = self
            .store
            .extension_by_name(name)
            .map_err(err)?
            .map(|(_, e)| e);
        let text_field = |key: &str, fallback: &str| -> String {
            req.get(key)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| fallback.to_string())
        };
        let cmd = text_field(
            "cmd",
            existing.as_ref().map(|e| e.cmd.as_str()).unwrap_or(""),
        );
        let url = text_field(
            "url",
            existing.as_ref().map(|e| e.url.as_str()).unwrap_or(""),
        );
        if cmd.is_empty() == url.is_empty() {
            return Err(
                "a hook needs exactly one of cmd (stdio guest) or url (http endpoint)".into(),
            );
        }
        let on = if let Some(v) = req.get("on") {
            match v {
                Value::String(s) => s
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => return Err("on must be a comma-separated string or an array".into()),
            }
        } else {
            existing.as_ref().map(|e| e.on.clone()).unwrap_or_default()
        };
        if !url.is_empty() && on.is_empty() {
            return Err("an http hook needs on (event kinds)".into());
        }
        if !url.is_empty() && !url.starts_with("http://") {
            return Err("an http hook url must be a loopback http:// endpoint".into());
        }
        let idle_ttl = match req.get("idle_ttl") {
            Some(v) => v
                .as_u64()
                .ok_or("idle_ttl must be a non-negative integer")?,
            None => existing.as_ref().map(|e| e.idle_ttl).unwrap_or(60),
        };
        let bool_u8 = |key: &str, fallback: u8| -> u8 {
            match req.get(key) {
                Some(Value::Bool(b)) => u8::from(*b),
                Some(Value::Number(n)) => n.as_u64().map(|v| v.min(1) as u8).unwrap_or(fallback),
                _ => fallback,
            }
        };
        let resident = bool_u8(
            "resident",
            existing.as_ref().map(|e| e.resident).unwrap_or(0),
        );
        let enabled = bool_u8("enabled", existing.as_ref().map(|e| e.enabled).unwrap_or(1));
        let (rule, condition) =
            Self::rule_from_req(req, existing.as_ref().map(|e| e.condition.as_str()))?;
        let (id, created) = self
            .store
            .extension_upsert(
                name,
                &cmd,
                &url,
                &on,
                idle_ttl,
                resident,
                enabled,
                &condition,
                now_ms(),
            )
            .map_err(err)?;
        Ok(json!({
            "id": id, "created": created, "enabled": enabled,
            "cmd": cmd, "url": url, "on": on, "idle_ttl": idle_ttl, "resident": resident,
            "domain": rule.domain, "selector": rule.selector, "text": rule.text,
        }))
    }

    fn hook_delete(&mut self, req: &Value) -> Result<Value, String> {
        let name = req
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() {
            return Err("hook name required".into());
        }
        let deleted = self.store.extension_delete_by_name(name).map_err(err)?;
        Ok(json!({ "deleted": deleted, "name": name }))
    }

    // --- the extraction table (ns 15): `tpl:<name>` or `site:<host>` rows ---

    fn extract_rule_set(&mut self, req: &Value) -> Result<Value, String> {
        let key = req.get("key").and_then(Value::as_str).unwrap_or("").trim();
        let valid_key =
            key.starts_with("tpl:") || key.starts_with("site:") || key.starts_with("rule:");
        if !valid_key || key.len() < 5 {
            return Err(
                "export rule: key must be `tpl:<name>`, `site:<host>` or `rule:<name>`".into(),
            );
        }
        let mut row = self
            .store
            .extract_rule_by_key(key)
            .map_err(err)?
            .map(|(_, r)| r)
            .unwrap_or(skiff_store::ExtractRule {
                key: key.to_string(),
                enabled: 1,
                ..Default::default()
            });
        let text = |field: &str, into: &mut String| {
            if let Some(v) = req.get(field).and_then(Value::as_str) {
                *into = v.trim().to_string();
            }
        };
        text("template", &mut row.template);
        text("content", &mut row.content);
        text("drop", &mut row.drop);
        text("images", &mut row.images);
        text("links", &mut row.links);
        text("meta", &mut row.meta);
        text("filename", &mut row.filename);
        if let Some(v) = req.get("minWidth").and_then(Value::as_u64) {
            row.min_width = v as u32;
        }
        // A console sends a checkbox; a script sends `1`. Both mean the same thing.
        if let Some(v) = req
            .get("h1")
            .and_then(|v| v.as_bool().or_else(|| v.as_u64().map(|n| n != 0)))
        {
            row.h1 = u8::from(v);
        }
        if let Some(v) = req.get("enabled").and_then(Value::as_bool) {
            row.enabled = u8::from(v);
        }
        let mut hook = self
            .store
            .extract_hook_by_key(key)
            .map_err(err)?
            .map(|(_, hook)| hook)
            .unwrap_or_else(|| skiff_store::ExtractHook {
                key: key.to_string(),
                enabled: row.enabled,
                ..Default::default()
            });
        if let Some(v) = req.get("match") {
            let condition = match v {
                Value::Object(_) => v.clone(),
                Value::String(text) if text.trim().is_empty() => json!({}),
                Value::String(text) => serde_json::from_str::<Value>(text)
                    .map_err(|e| format!("export rule: match is not JSON: {e}"))?,
                _ => return Err("export rule: match must be an object or JSON object".into()),
            };
            if !condition.is_object() {
                return Err("export rule: match must be a JSON object".into());
            }
            hook.matcher = if condition.as_object().is_some_and(|obj| obj.is_empty()) {
                String::new()
            } else {
                condition.to_string()
            };
        } else if let Some(v) = req.get("matcher").and_then(Value::as_str) {
            hook.matcher = v.trim().to_string();
        }
        if let Some(v) = req.get("source").and_then(Value::as_str) {
            hook.source = v.to_string();
        }
        row.updated_at = now_ms();
        let (id, created) = self.store.extract_rule_put(&row).map_err(err)?;
        if hook.source.trim().is_empty() && hook.matcher.trim().is_empty() {
            let _ = self.store.extract_hook_delete(key).map_err(err)?;
        } else {
            hook.key = key.to_string();
            hook.enabled = row.enabled;
            hook.updated_at = row.updated_at;
            self.store.extract_hook_put(&hook).map_err(err)?;
        }
        Ok(json!({ "key": key, "id": id, "created": created }))
    }

    fn extract_rule_del(&mut self, req: &Value) -> Result<Value, String> {
        let key = req.get("key").and_then(Value::as_str).unwrap_or("").trim();
        if key.is_empty() {
            return Err("export rule: key required".into());
        }
        let deleted = self.store.extract_rule_delete(key).map_err(err)?;
        let deleted_hook = self.store.extract_hook_delete(key).map_err(err)?;
        Ok(json!({ "deleted": deleted || deleted_hook, "key": key }))
    }

    // --- one config key, typed by what the key is ---

    fn setting_set(&mut self, req: &Value) -> Result<Value, String> {
        let key = req.get("key").and_then(Value::as_str).unwrap_or("").trim();
        if key.is_empty() {
            return Err("setting: key required".into());
        }
        let Some(kind) = crate::config::kind_of(key) else {
            return Err(format!("setting: {key} is not a key the extension reads"));
        };
        let text = match req.get("value") {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => return Err(format!("setting: {key} needs a value")),
        };
        // Refuse what cannot be read back: a row the console cannot render is worse than no row.
        if crate::config::parse_value(kind, &text).is_none() {
            return Err(format!("setting: {key} is {kind:?}, not {text:?}"));
        }
        if let Some(choices) = crate::config::choices_of(key)
            && !choices.contains(&text.as_str())
        {
            return Err(format!(
                "setting: {key} must be one of {}",
                choices.join(", ")
            ));
        }
        if matches!(key, "searchNext" | "searchPrev") && skiff_keys::parse_key(&text).is_none() {
            return Err(format!("setting: {key} must be a key such as n or Alt+n"));
        }
        let (id, created) = self.store.setting_put(key, &text, now_ms()).map_err(err)?;
        if self.reload_config() {
            self.publish_config();
        }
        Ok(json!({ "key": key, "id": id, "created": created }))
    }

    /// Drop an override so the file's value answers again. With `key`, that one key; with `group`,
    /// every override in that config group. Either way the merged config is refolded and pushed.
    fn setting_reset(&mut self, req: &Value) -> Result<Value, String> {
        if let Some(key) = req
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            if key != "keybindings"
                && !crate::config::key_infos()
                    .iter()
                    .any(|info| info.key == key)
            {
                return Err(format!("setting: unknown key {key:?}"));
            }
            let removed = self.store.setting_delete(key).map_err(err)?;
            if self.reload_config() {
                self.publish_config();
            }
            return Ok(json!({ "key": key, "removed": removed }));
        }
        let group = req
            .get("group")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let Some(keys) = crate::config::group_keys(group) else {
            return Err(format!("setting: unknown group {group:?}"));
        };
        let mut removed = 0u32;
        for (_, key) in keys {
            if self.store.setting_delete(key).map_err(err)? {
                removed += 1;
            }
        }
        if self.reload_config() {
            self.publish_config();
        }
        Ok(json!({ "group": group, "removed": removed }))
    }

    /// The store's config surface as sparse KDL (settings overrides, keybindings, modifiers,
    /// hooks/extensions, adblock rules, extraction rules). Content rows are never included.
    fn config_export(&self) -> Result<Value, String> {
        let kdl_text = crate::config_kdl::export(&self.store)?;
        Ok(json!({ "kdl": kdl_text }))
    }

    /// Import KDL into the store's config surface. `merge` overwrites only named rows;
    /// `overwrite` clears the config surface first. Validation happens before any write.
    fn config_import(&mut self, req: &Value) -> Result<Value, String> {
        let kdl_text = req
            .get("kdl")
            .and_then(Value::as_str)
            .ok_or("config_import needs kdl")?;
        let mode = req.get("mode").and_then(Value::as_str).unwrap_or("merge");
        let out = crate::config_kdl::import(&mut self.store, kdl_text, mode)?;
        if self.reload_config() {
            self.publish_config();
        }
        self.publish_adblock();
        Ok(out)
    }

    // --- the managed half of adblock: the filter string IS the identity ---

    fn adblock_set(&mut self, req: &Value) -> Result<Value, String> {
        let filter = req
            .get("filter")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .ok_or("adblock_set needs a filter")?
            .to_string();
        if !filter.starts_with("||") && !filter.contains('/') && !filter.contains('*') {
            // A bare host is what people type and what silently matches nothing.
            return Err(format!(
                "filter {filter:?} looks like a bare host — write it as \"||{filter}^\""
            ));
        }
        let existing = self
            .store
            .ad_rule_by_filter(&filter)
            .map_err(err)?
            .map(|(_, r)| r);
        let note = req
            .get("note")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|r| r.note.clone()))
            .unwrap_or_default();
        let enabled = match req.get("enabled").and_then(Value::as_u64) {
            Some(v) => u8::from(v != 0),
            None => existing.as_ref().map(|r| r.enabled).unwrap_or(1),
        };
        let (id, created) = self
            .store
            .ad_rule_upsert(&filter, &note, enabled, now_ms())
            .map_err(err)?;
        self.publish_adblock();
        Ok(
            json!({ "id": id, "created": created, "filter": filter, "enabled": enabled, "synced": 0 }),
        )
    }

    fn adblock_delete(&mut self, req: &Value) -> Result<Value, String> {
        let filter = req
            .get("filter")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .ok_or("adblock_delete needs a filter")?
            .to_string();
        let deleted = self.store.ad_rule_delete_by_filter(&filter).map_err(err)?;
        if deleted {
            self.publish_adblock();
        }
        Ok(json!({ "deleted": deleted, "filter": filter }))
    }
}

/// Millisecond clock, the unit every `updated_at` in the store uses.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ================= page writes =================

impl Verbs {
    /// Whole-set replace, not a toggle: the console sends the set it drew, and a toggle per chip would
    /// race a reply that arrives out of order.
    fn set_tags(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req.get("page_id").and_then(Value::as_u64).unwrap_or(0);
        let pk = PageKey { id: page_id };
        self.store
            .pages
            .get_row(&pk)
            .map_err(err)?
            .filter(|p| p.deleted_at == 0)
            .ok_or(format!("page {page_id} not found"))?;
        let ids: Vec<u32> = req
            .get("tag_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_u64().map(|n| n as u32))
                    .collect()
            })
            .unwrap_or_default();
        self.store
            .page_tag_replace(&pk, &ids, now_ms())
            .map_err(err)?;
        Ok(json!({ "page_id": page_id, "tag_ids": ids }))
    }

    /// The console's mark: `unread`, `read`, `pinned`. A pin freezes the open log; the log itself is
    /// never erased.
    fn set_state(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let state = req
            .get("state")
            .and_then(Value::as_str)
            .ok_or("state required")?;
        let mark =
            skiff_store::PageMark::parse(state).ok_or("state must be unread, read or pinned")?;
        self.store.set_mark(page_id, mark, now_ms()).map_err(err)?;
        Ok(json!({ "page_id": page_id, "state": state }))
    }

    /// The page's pin: `pinned: true|false`. Orthogonal to read/unread, so the console row and the
    /// page's status bar can each own one axis without clearing the other. Pin is a reader's mark on
    /// any row, documents included: a document's root is not auto-pinned and there is no pin
    /// identity to keep single (the reader dedupes its root by url).
    fn set_pin(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let pinned = req
            .get("pinned")
            .and_then(Value::as_bool)
            .ok_or("pinned (boolean) required")?;
        self.store
            .set_pinned(page_id, pinned, now_ms())
            .map_err(err)?;
        let st = self.store.page_state(page_id).map_err(err)?;
        Ok(json!({
            "page_id": page_id,
            "pinned": st.is_pinned(),
            "read": st.read(),
        }))
    }

    /// The instance row of the store's current context, if the context has one. A context with no
    /// row yet has no pages either, so "no instance" and "no row" are the same answer.
    fn current_instance(&self) -> Result<Option<u32>, String> {
        let ctx = ctx_name(&self.store)?;
        Ok(self
            .store
            .instance_for_context(&ctx)
            .map_err(err)?
            .map(|(k, _)| k.id))
    }

    /// The row `url` already has in the current context (fragment ignored): one url is one row,
    /// whatever its pin, and a document answers its root (`page_by_url`). The open doors ask this
    /// before making a tab, so a link the list already holds is focused (a live row's tab) or
    /// revived under its own id instead of copied. `live` tells a navigation redirect whether a tab
    /// holds the row: a closed row is not redirected, the landing `/page_open` revives it in place.
    fn page_for_url(&self, req: &Value) -> Result<Value, String> {
        let url = req.get("url").and_then(Value::as_str).unwrap_or("");
        if url.is_empty() {
            return Ok(json!({ "ok": true, "page_id": null, "live": false }));
        }
        let row = match self.current_instance()? {
            Some(inst) => self.store.page_by_url(inst, url).map_err(err)?,
            None => None,
        };
        let live = match &row {
            Some(k) => self
                .store
                .pages
                .get_row(k)
                .map_err(err)?
                .is_some_and(|p| p.closed_at == 0),
            None => false,
        };
        Ok(json!({ "ok": true, "page_id": row.map(|k| k.id), "live": live }))
    }

    /// Page-tree relations needed when a tab closes and the tree picks the next page: the closed
    /// page's parent, plus its open siblings and its parent's open siblings, each in the order the
    /// caller's `open` list gave (strip order). `open` is the remaining strip's page ids; ids that
    /// are not store rows or are deleted are ignored. Read-only and limited to those ids, so the
    /// browser can ask on `z`/`Z` without scanning the tree.
    fn page_close_family(&self, req: &Value) -> Result<Value, String> {
        let page_id = req.get("page_id").and_then(Value::as_u64).unwrap_or(0);
        let open: Vec<u64> = req
            .get("open")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_u64)
                    .filter(|id| *id != 0 && *id != page_id)
                    .collect()
            })
            .unwrap_or_default();
        if page_id == 0 {
            return Ok(json!({
                "ok": true, "parent_id": 0, "siblings": [], "parent_siblings": [],
            }));
        }
        let Some(row) = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
        else {
            return Ok(json!({
                "ok": true, "parent_id": 0, "siblings": [], "parent_siblings": [],
            }));
        };
        let parent_id = row.parent_id;
        let parent_parent = if parent_id != 0 {
            self.store
                .pages
                .get_row(&PageKey { id: parent_id })
                .map_err(err)?
                .map(|p| p.parent_id)
        } else {
            None
        };
        let mut siblings = Vec::new();
        let mut parent_siblings = Vec::new();
        for id in open {
            let Some(p) = self.store.pages.get_row(&PageKey { id }).map_err(err)? else {
                continue;
            };
            if p.deleted_at != 0 {
                continue;
            }
            if p.parent_id == parent_id {
                siblings.push(id);
            }
            if parent_id != 0
                && let Some(grandparent) = parent_parent
                && id != parent_id
                && p.parent_id == grandparent
            {
                parent_siblings.push(id);
            }
        }
        Ok(json!({
            "ok": true,
            "parent_id": parent_id,
            "siblings": siblings,
            "parent_siblings": parent_siblings,
        }))
    }

    /// Fold duplicate URL rows in each context into their identity row (`dedupe_urls` in the store).
    /// The daemon runs this once at startup so a store written before the global URL rule heals
    /// before any window reads the list; the verb is the same call on demand. A captured page
    /// directory moves to the kept row when the kept row has none (best effort).
    fn dedupe_urls(&mut self, _req: &Value) -> Result<Value, String> {
        let merges = self.store.dedupe_urls(now_ms()).map_err(err)?;
        let mut rows = Vec::new();
        for (kept, removed) in &merges {
            let keep_dir = crate::pages::dir(&self.data_dir, *kept);
            if !keep_dir.exists() {
                for id in removed {
                    let dir = crate::pages::dir(&self.data_dir, *id);
                    if dir.exists() {
                        if let Some(parent) = keep_dir.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::rename(&dir, &keep_dir);
                        break;
                    }
                }
            }
            rows.push(json!({ "kept": kept, "removed": removed }));
        }
        if !merges.is_empty() {
            self.publish_delta();
        }
        Ok(json!({ "ok": true, "merged": rows }))
    }

    /// Reclaim the store's dead bytes (fjall major compaction) and make that durable.
    fn compact(&self) -> Result<Value, String> {
        self.store.compact().map_err(err)?;
        Ok(json!({ "ok": true }))
    }

    /// One page row by id, for the page-side status bar (it knows itself by URL, the browser
    /// gives it its row id). Carries the tags as paths so the bar does not re-walk the forest on
    /// every page load; the ids stay the row's own business.
    fn page_get(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let pk = PageKey { id: page_id };
        let p = self
            .store
            .pages
            .get_row(&pk)
            .map_err(err)?
            .filter(|p| p.deleted_at == 0)
            .ok_or(format!("page {page_id} not found"))?;
        let inst = self
            .store
            .instances
            .get_row(&skiff_store::InstanceKey { id: p.instance_id })
            .map_err(err)?
            .ok_or(format!("no instance for page {page_id}"))?;
        let tag_ids: Vec<u32> = self
            .store
            .tags_of_page(&pk)
            .map_err(err)?
            .into_iter()
            .map(|k| k.id)
            .collect();
        let state = self.store.page_state(page_id).map_err(err)?;
        let kind = if self.store.feed_get(page_id).map_err(err)?.is_some() {
            "rss"
        } else {
            "web"
        };
        let row = page_row(pk, &p, &inst, tag_ids.clone(), &state, kind);
        let (rows, by_parent) = forest_rows(&self.store)?;
        let mut paths: std::collections::HashMap<u32, (String, bool, Option<i32>)> =
            std::collections::HashMap::new();
        fn walk(
            rows: &ForestRows,
            by_parent: &KidMap,
            i: usize,
            prefix: &str,
            out: &mut std::collections::HashMap<u32, (String, bool, Option<i32>)>,
        ) {
            let (k, t) = &rows[i];
            let path = if prefix.is_empty() {
                t.name.clone()
            } else {
                format!("{prefix}::{}", t.name)
            };
            out.insert(
                k.id,
                (
                    path.clone(),
                    prefix.is_empty(),
                    Some(t.rank).filter(|r| *r != 0),
                ),
            );
            if let Some(kids) = by_parent.get(&(k.id as i64)) {
                for &c in kids {
                    walk(rows, by_parent, c, &path, out);
                }
            }
        }
        for i in 0..rows.len() {
            if rows[i].1.parent_id == -1 {
                walk(&rows, &by_parent, i, "", &mut paths);
            }
        }
        let tags: Vec<Value> = tag_ids
            .iter()
            .filter_map(|id| {
                paths.get(id).map(|(path, root, rank)| {
                    json!({ "id": id, "path": path, "root": root, "rank": rank })
                })
            })
            .collect();
        Ok(json!({ "page": row, "tags": tags }))
    }

    /// The page's free-text comment: `comment` (string; `""` clears it). Lives in the page's
    /// PageState side row so every page read (`/ctx_pages`, `/page_get`, `/delta`) carries it, and
    /// the index can show the comment mark without a second lookup.
    fn set_comment(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let comment = req
            .get("comment")
            .and_then(Value::as_str)
            .ok_or("comment (string) required")?;
        if comment.len() > 64 * 1024 {
            return Err("comment too large (64 KiB max)".into());
        }
        self.store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
            .filter(|p| p.deleted_at == 0)
            .ok_or(format!("page {page_id} not found"))?;
        self.store.set_page_comment(page_id, comment).map_err(err)?;
        let saved = self.store.page_state(page_id).map_err(err)?;
        Ok(json!({ "page_id": page_id, "comment": saved.comment }))
    }

    /// The page's reading position (a compact locator such as `pdf:12:0.25` plus a percentage
    /// 0..=100). Stored in the PageState blob (v5), so `/page_get` and delta rows carry it to the
    /// reader on reopen; an empty locator clears it.
    fn set_progress(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let locator = req
            .get("locator")
            .and_then(Value::as_str)
            .ok_or("locator (string) required")?;
        if locator.len() > 256 {
            return Err("locator too long (256 bytes max)".into());
        }
        let percent = req
            .get("percent")
            .and_then(|v| v.as_f64().or_else(|| v.as_u64().map(|n| n as f64)))
            .unwrap_or(0.0);
        let percent = if percent.is_finite() {
            percent.clamp(0.0, 100.0).round() as u8
        } else {
            0
        };
        self.store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
            .filter(|p| p.deleted_at == 0)
            .ok_or(format!("page {page_id} not found"))?;
        self.store
            .set_page_progress(page_id, locator, percent)
            .map_err(err)?;
        let saved = self.store.page_state(page_id).map_err(err)?;
        Ok(json!({
            "page_id": page_id,
            "progress": saved.progress,
            "percent": saved.percent,
        }))
    }

    /// Mark a chapter of the current document: create its row path under the document root
    /// (`a/b/c` → nested child rows) parented by the view row's root. Only the path the reader
    /// marked is created; other chapters of the outline are never written (ADR-0012).
    fn bookmark(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let view = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
            .filter(|p| p.deleted_at == 0)
            .ok_or(format!("page {page_id} not found"))?;
        let root_id = view.parent_id;
        if root_id == 0 {
            return Err("page is not a document view".into());
        }
        let root = self
            .store
            .pages
            .get_row(&PageKey { id: root_id })
            .map_err(err)?
            .filter(|p| p.deleted_at == 0 && p.target_id.is_empty())
            .ok_or("no document root under this page")?;
        let locator = req.get("locator").and_then(Value::as_str).unwrap_or("");
        if locator.len() > 256 {
            return Err("locator too long (256 bytes max)".into());
        }
        let mut path: Vec<String> = req
            .get("path")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if path.is_empty() {
            let title = req
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("path or title required")?;
            path.push(title.to_string());
        }
        if path.len() > 32 {
            path.truncate(32);
        }
        let base = url_base(&root.url).to_string();
        let url = if locator.is_empty() {
            base
        } else {
            format!("{base}#skiff={locator}")
        };
        let ts = now_ms();
        let mut parent = root_id;
        let mut created = 0u64;
        for segment in &path {
            let existing = self
                .store
                .page_children(parent)
                .map_err(err)?
                .into_iter()
                .find(|(_, p)| {
                    p.target_id.is_empty() && p.parent_id == parent && p.title == *segment
                });
            parent = match existing {
                Some((k, _)) => k.id,
                None => {
                    let k = self
                        .store
                        .insert_doc_child(root.instance_id, parent, &url, segment, ts)
                        .map_err(err)?;
                    created += 1;
                    k.id
                }
            };
        }
        Ok(json!({
            "page_id": parent,
            "root_id": root_id,
            "created": created,
            "path": path,
        }))
    }

    fn set_rank(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let axis = req
            .get("axis")
            .and_then(Value::as_str)
            .and_then(skiff_store::RankAxis::parse)
            .ok_or("axis must be importance, urgency or aversion")?;
        let value = req.get("value").and_then(Value::as_u64).unwrap_or(0) as u8;
        self.store
            .set_page_rank(page_id, axis, value)
            .map_err(err)?;
        Ok(json!({ "page_id": page_id, "value": value.min(5) }))
    }

    /// The page finished itself. This is the only path that reads a page going away as "read": a window
    /// that merely disappears leaves the row unread, because `closed_at` says the window went, not that
    /// the reader was done.
    fn mark_done(&mut self, req: &Value) -> Result<Value, String> {
        let ts = now_ms();
        let pk = match req.get("page_id").and_then(Value::as_u64) {
            Some(id) => PageKey { id },
            None => {
                let url = req
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or("page_id or url required")?;
                self.store
                    .open_page_by_url(url)
                    .map_err(err)?
                    .ok_or_else(|| format!("no open page at {url}"))?
            }
        };
        self.store.mark_done(pk.id, ts).map_err(err)?;
        // The answer is the page's state, not the ask: a pinned page keeps its own mark.
        let st = self.store.page_state(pk.id).map_err(err)?;
        Ok(json!({ "page_id": pk.id, "done_at": st.done, "pinned": st.is_pinned() }))
    }

    /// An agent's digest: the markdown becomes a file (under `<data>/md` by title, or at `path`), a
    /// closed page row of its own (no picture — there is nothing to look at), and every http(s) link
    /// it mentions a child row through `parent_id`. A link the store already holds is reused rather
    /// than copied, and keeps the parent it had.
    fn brief(&mut self, req: &Value) -> Result<Value, String> {
        let markdown = req.get("markdown").and_then(Value::as_str).unwrap_or("");
        if markdown.trim().is_empty() {
            return Err("brief: empty markdown".into());
        }
        if markdown.len() > 16 * 1024 * 1024 {
            return Err("brief: markdown too large".into());
        }
        let title = req
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() {
            return Err("brief: need a title".into());
        }
        let inst = self.instance()?;
        let want = req
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                crate::export::resolve_path(p, &self.data_dir)
                    .unwrap_or_else(|_| std::path::PathBuf::from(p))
            });
        let (path, display) =
            crate::export::write_document(&self.data_dir, &title, markdown, want.as_deref())?;
        let url = format!("file://{}", path.display());
        let ts = now_ms();
        let page = self.store.collect_page(inst, &url, ts).map_err(err)?;
        self.store.set_page_title(page, &title).map_err(err)?;
        // One scan, then a lookup per link: a brief may name forty of them, and forty scans over a
        // store of thousands is the wrong shape.
        let existing: std::collections::HashMap<String, u64> = self
            .store
            .pages_of_instance(inst, false)
            .map_err(err)?
            .into_iter()
            .map(|(k, p)| (p.url, k.id))
            .collect();
        let parent = PageKey { id: page };
        let (mut children, mut reused) = (0u32, 0u32);
        for (text, link) in crate::export::links_in(markdown) {
            if link == url {
                continue;
            }
            match existing.get(&link) {
                Some(_) => reused += 1,
                None => {
                    let id = self.store.collect_page(inst, &link, ts).map_err(err)?;
                    if !text.is_empty() {
                        self.store.set_page_title(id, &text).map_err(err)?;
                    }
                    if id != page {
                        let child = PageKey { id };
                        self.store.set_parent_once(&child, &parent).map_err(err)?;
                    }
                }
            }
            children += 1;
        }
        Ok(json!({
            "page_id": page,
            "title": title,
            "url": url,
            "path": path.display().to_string(),
            "display": display,
            "children": children,
            "reused": reused,
        }))
    }

    /// A digest is dismissed as a whole: the page and the pages it opened.
    fn brief_done(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req.get("page_id").and_then(Value::as_u64).unwrap_or(0);
        self.store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
            .ok_or(format!("page {page_id} not found"))?;
        let ts = now_ms();
        let mut marked = 1u32;
        self.store.mark_done(page_id, ts).map_err(err)?;
        // Children of this page, by the parent index — not a walk over every page of the instance.
        for (k, _) in self.store.page_children(page_id).map_err(err)? {
            self.store.mark_done(k.id, ts).map_err(err)?;
            marked += 1;
        }
        Ok(json!({ "page_id": page_id, "marked": marked }))
    }

    fn rss_proxy(&self) -> Option<String> {
        if let Some(proxy) = self
            .config
            .get("browserProxy")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !matches!(*s, "none" | "off"))
        {
            return Some(proxy.to_string());
        }
        // Feeds take the wildcard proxy rule when no legacy browserProxy setting remains.
        self.store
            .proxy_rules_all()
            .ok()?
            .into_iter()
            .filter(|(_, r)| r.enabled != 0)
            .find(|(_, r)| {
                let d = r.domain.trim();
                d.is_empty() || d == "*"
            })
            .map(|(_, r)| r.proxy)
            .filter(|s| !s.is_empty() && !matches!(s.as_str(), "none" | "off"))
    }

    fn apply_feed(
        &mut self,
        page: u64,
        url: &str,
        feed: crate::rss::Feed,
        etag: String,
        last_modified: String,
        ts: u64,
    ) -> Result<Value, String> {
        let title = if feed.title.trim().is_empty() {
            url.to_string()
        } else {
            feed.title.trim().to_string()
        };
        self.store.set_page_title(page, &title).map_err(err)?;
        let previous: std::collections::HashSet<String> = self
            .store
            .feed_content_get(page)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<Value>(&json).ok())
            .and_then(|value| value.as_array().cloned())
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row["link"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for entry in feed.entries.iter() {
            let link = entry.link.trim();
            if link.is_empty() || link == url || !seen.insert(link.to_string()) {
                continue;
            }
            entries.push(json!({
                "title": entry.title.trim(),
                "link": link,
                "summary": entry.summary,
                "content": entry.content,
                "published": entry.published,
            }));
            if entries.len() >= FEED_MAX_ENTRIES {
                break;
            }
        }
        let new_count = entries
            .iter()
            .filter(|entry| {
                entry["link"]
                    .as_str()
                    .is_some_and(|link| !previous.contains(link))
            })
            .count();
        let total = entries.len();
        let json = Value::Array(entries).to_string();
        self.store.feed_content_put(page, &json).map_err(err)?;
        self.store
            .feed_put(
                page,
                &skiff_store::Feed {
                    url: url.to_string(),
                    site_url: feed.site_url,
                    etag,
                    last_modified,
                    fetched_at: ts,
                    last_error: String::new(),
                },
            )
            .map_err(err)?;
        Ok(json!({
            "ok": true,
            "page_id": page,
            "title": title,
            "entries": total,
            "new": new_count,
        }))
    }

    fn feed_view(&self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let row = self.page_facts(page_id)?;
        let feed = self
            .store
            .feed_get(page_id)
            .map_err(err)?
            .ok_or_else(|| format!("page {page_id} is not a feed"))?;
        let entries: Value = self
            .store
            .feed_content_get(page_id)
            .map_err(err)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_else(|| json!([]));
        Ok(json!({
            "ok": true,
            "page_id": page_id,
            "title": row.title,
            "url": row.url,
            "site_url": feed.site_url,
            "fetched_at": feed.fetched_at,
            "last_error": feed.last_error,
            "entries": entries,
        }))
    }

    fn refresh_feed_page(&mut self, page: u64) -> Result<Value, String> {
        let page_row = self
            .store
            .pages
            .get_row(&PageKey { id: page })
            .map_err(err)?
            .ok_or_else(|| format!("feed page {page} not found"))?;
        if page_row.deleted_at != 0 {
            return Err("feed source is deleted".into());
        }
        let feed = self
            .store
            .feed_get(page)
            .map_err(err)?
            .ok_or_else(|| format!("page {page} is not a feed"))?;
        let proxy = self.rss_proxy();
        match crate::rss::fetch(&feed.url, &feed.etag, &feed.last_modified, proxy.as_deref()) {
            Ok(crate::rss::Fetched::NotModified) => {
                let mut next = feed;
                next.fetched_at = now_ms();
                next.last_error.clear();
                self.store.feed_put(page, &next).map_err(err)?;
                Ok(json!({ "ok": true, "page_id": page, "not_modified": true }))
            }
            Ok(crate::rss::Fetched::Changed {
                feed: parsed,
                etag,
                last_modified,
            }) => {
                let ts = now_ms();
                let url = feed.url.clone();
                self.apply_feed(page, &url, parsed, etag, last_modified, ts)
            }
            Err(e) => {
                let mut failed = feed;
                failed.fetched_at = now_ms();
                failed.last_error = e.clone();
                self.store.feed_put(page, &failed).map_err(err)?;
                Err(e)
            }
        }
    }

    fn feed_add(&mut self, req: &Value) -> Result<Value, String> {
        let url = req
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .ok_or("feed_add: need an http(s) feed url")?
            .to_string();
        if let Some((k, _)) = self
            .store
            .feeds_all()
            .map_err(err)?
            .into_iter()
            .find(|(_, f)| f.url == url)
        {
            return self.refresh_feed_page(k.page);
        }
        let proxy = self.rss_proxy();
        let fetched = crate::rss::fetch(&url, "", "", proxy.as_deref())?;
        let crate::rss::Fetched::Changed {
            feed,
            etag,
            last_modified,
        } = fetched
        else {
            return Err("feed answered 304 on first fetch".into());
        };
        let ts = now_ms();
        let inst = self.instance()?;
        let page = self.store.collect_page(inst, &url, ts).map_err(err)?;
        self.apply_feed(page, &url, feed, etag, last_modified, ts)
    }

    fn feed_refresh(&mut self, req: &Value) -> Result<Value, String> {
        if let Some(page) = req.get("page_id").and_then(Value::as_u64) {
            return self.refresh_feed_page(page);
        }
        let rows = self.store.feeds_all().map_err(err)?;
        let mut results = Vec::new();
        for (k, _) in rows {
            match self.refresh_feed_page(k.page) {
                Ok(value) => results.push(value),
                Err(e) => results.push(json!({ "ok": false, "page_id": k.page, "err": e })),
            }
        }
        Ok(json!({ "ok": true, "refreshed": results.len(), "results": results }))
    }

    fn feed_list(&self) -> Result<Value, String> {
        let mut out = Vec::new();
        for (k, feed) in self.store.feeds_all().map_err(err)? {
            let page = self
                .store
                .pages
                .get_row(&PageKey { id: k.page })
                .map_err(err)?;
            let title = page.as_ref().map(|p| p.title.clone()).unwrap_or_default();
            let entries = self
                .store
                .feed_content_get(k.page)
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<Value>(&json).ok())
                .and_then(|value| value.as_array().map(|a| a.len()))
                .unwrap_or(0);
            out.push(json!({
                "page_id": k.page,
                "url": feed.url,
                "site_url": feed.site_url,
                "title": title,
                "entries": entries,
                "fetched_at": feed.fetched_at,
                "last_error": feed.last_error,
            }));
        }
        Ok(json!({ "feeds": out }))
    }

    /// Periodic refresh entry point for the daemon's background tick: fetch every feed whose last
    /// attempt is older than the interval, then push one delta for all writes. Caller holds the
    /// Verbs mutex; the function publishes the delta itself.
    pub fn refresh_feeds_due(&mut self) {
        let now = now_ms();
        let rows = match self.store.feeds_all() {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("feeds: cannot list: {e}");
                return;
            }
        };
        for (k, feed) in rows {
            if feed.fetched_at == 0 || now.saturating_sub(feed.fetched_at) >= FEED_INTERVAL_MS {
                let alive = self
                    .store
                    .pages
                    .get_row(&PageKey { id: k.page })
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.deleted_at == 0);
                if !alive {
                    continue;
                }
                if let Err(e) = self.refresh_feed_page(k.page) {
                    eprintln!("feeds: page {}: {e}", k.page);
                }
            }
        }
        self.publish_delta();
    }

    /// Soft delete: the row stays, `deleted_at` is set. The store enforces the two rules (closed, and
    /// not pinned) so no caller has to remember them. A document's root is the book's entry row and
    /// its chapters and views are rows of the same book, so deleting a root deletes the subtree.
    fn delete_page(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let ts = now_ms();
        let root = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?;
        let subtree = match &root {
            Some(row) if is_doc_root(row) => self.doc_subtree(page_id)?,
            _ => Vec::new(),
        };
        self.store
            .delete_page(&PageKey { id: page_id }, ts)
            .map_err(err)?;
        self.forget_held(page_id)?;
        for (k, child) in subtree {
            if child.deleted_at != 0 {
                continue;
            }
            // Chapters are outline entries and stay live; the store's delete rule wants a closed
            // row, so close first. A view still holding a tab closes its tab too.
            if child.closed_at == 0 {
                self.store.close_page_unread(&k, ts).map_err(err)?;
                self.forget_held(k.id)?;
            }
            if !child.target_id.is_empty() {
                self.tell_window_close(k.id);
            }
            self.store.delete_page(&k, ts).map_err(err)?;
        }
        Ok(json!({ "page_id": page_id }))
    }

    /// Close the row. The window half is `/close`'s open end (PLAN P3): the store-side answer is
    /// "the row is closed", and the page in a window is closed by its own `z` key today.
    ///
    /// For a document the root row is the book's entry: closing the root closes its open views (and
    /// their tabs) too, while closing a view closes the root when it was the book's last one.
    fn close_page(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let ts = now_ms();
        let before = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?;
        let target = self
            .store
            .close_page(&PageKey { id: page_id }, ts)
            .map_err(err)?
            .ok_or(format!("page {page_id} is not open"))?;
        // Closing by name is closing the page: it leaves the session too, or the next start would bring
        // back the very row the reader just closed.
        self.forget_held(page_id)?;
        // A row is not a tab: ask the window holding this page to close its browser too. The tab's
        // `do_close` updates the strip and clears the active mark; without this frame the page stayed
        // on screen (and `/active_page` kept naming the closed row).
        self.tell_window_close(page_id);
        if let Some(row) = &before {
            if is_doc_root(row) {
                let views: Vec<(PageKey, Page)> = self
                    .store
                    .page_children(page_id)
                    .map_err(err)?
                    .into_iter()
                    .filter(|(_, p)| {
                        p.deleted_at == 0 && p.closed_at == 0 && !p.target_id.is_empty()
                    })
                    .collect();
                for (k, _) in views {
                    self.store.close_page_unread(&k, ts).map_err(err)?;
                    self.forget_held(k.id)?;
                    self.tell_window_close(k.id);
                }
            } else {
                self.close_doc_root_if_idle(row.parent_id, page_id)?;
            }
        }
        Ok(json!({ "page_id": page_id, "target_id": target }))
    }

    /// Ask the window holding `page_id` to close its tab (`/close_page`).
    fn tell_window_close(&self, page_id: u64) {
        if let Ok(inventory) = self.windows() {
            let inventory = inventory.clone();
            let holder = inventory.windows().into_iter().find_map(|w| {
                w.pages
                    .iter()
                    .find(|h| h.page_id == page_id)
                    .map(|h| (w.id, h.target_id.clone()))
            });
            if let Some((window, target_id)) = holder {
                let frame =
                    json!({ "verb": "/close_page", "page_id": page_id, "target_id": target_id });
                let _ = inventory.deliver(&window, &frame.to_string());
            }
        }
    }

    /// Close a book's root row when no view of it is open any more. `left` is the row that just
    /// closed or navigated out of the subtree; chapter rows carry no browser target and do not keep
    /// the book open.
    fn close_doc_root_if_idle(&mut self, root_id: u64, left: u64) -> Result<(), String> {
        if root_id == 0 {
            return Ok(());
        }
        let Some(root) = self
            .store
            .pages
            .get_row(&PageKey { id: root_id })
            .map_err(err)?
        else {
            return Ok(());
        };
        if root.deleted_at != 0 || !is_doc_root(&root) {
            return Ok(());
        }
        let live_view = self
            .store
            .page_children(root_id)
            .map_err(err)?
            .into_iter()
            .any(|(k, p)| {
                k.id != left && p.deleted_at == 0 && p.closed_at == 0 && !p.target_id.is_empty()
            });
        if !live_view {
            self.store
                .close_page_unread(&PageKey { id: root_id }, now_ms())
                .map_err(err)?;
        }
        Ok(())
    }

    /// Every descendant row of `root_id`, depth-first.
    fn doc_subtree(&self, root_id: u64) -> Result<Vec<(PageKey, Page)>, String> {
        let mut out = Vec::new();
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            for (k, p) in self.store.page_children(id).map_err(err)? {
                if p.deleted_at != 0 {
                    continue;
                }
                stack.push(k.id);
                out.push((k, p));
            }
        }
        Ok(out)
    }

    // --- the two verbs that need a window ---
    //
    // Both answer with what they *did*, not with what they hope: a delivered frame names the window and
    // the target, and the window's own work (raise, activate) happens on its UI thread a turn later.
    // The frame has no reply by design — the click's answer must not wait on a browser process, and a
    // window that could not act has already left the inventory (see `Inventory::deliver`).

    fn list_windows(&self) -> Result<Value, String> {
        Ok(self.windows()?.to_json())
    }

    /// Raise the window that holds `page_id` and activate its tab. A page nobody holds is refused,
    /// naming the state: only the store knows the row is live, and only a window can raise itself.
    fn focus_page(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let row = self.page_facts(page_id)?;
        let locator = chapter_locator(&row);
        if let Some(locator) = &locator {
            if let Some(answer) = self.focus_chapter_view(page_id, &row, locator)? {
                return Ok(answer);
            }
        } else {
            self.kick_capture(page_id, &row.url, false);
        }
        let inventory = self.windows()?.clone();
        match inventory.decide(page_id, &row.url) {
            Decision::Focus { window, target_id } => {
                inventory
                    .deliver(&window, &focus_frame(page_id, &target_id))
                    .map_err(|e| format!("window {window}: {e}"))?;
                Ok(json!({
                    "page_id": page_id,
                    "action": "focus",
                    "window": window,
                    "target_id": target_id,
                }))
            }
            // A live row no window holds (its target died, or the daemon outlived the window) is
            // opened as a tab in the console's window, the same click an index row means.
            Decision::Open { window, url } => {
                let frame = json!({ "verb": "/tab_open", "window": window, "page_id": page_id, "url": url });
                inventory
                    .deliver(&window, &frame.to_string())
                    .map_err(|e| format!("window {window}: {e}"))?;
                Ok(json!({
                    "page_id": page_id,
                    "action": "open",
                    "window": window,
                    "url": url,
                }))
            }
            Decision::Detached => Err("no window is registered".to_string()),
        }
    }

    /// Make `page_id` visible: focus the window that holds it, else open a window on its url. A closed
    /// row and a live row are the same click from the reader's side, which is why this is one verb.
    ///
    /// The reopen itself is the window's: it opens a browser on the url, and the `/page_open` it reports
    /// carries this page id back (`page_id` → `upsert_target(…, prefer)`), so the arriving target revives
    /// *this* row instead of minting a second one. Nothing is written here — a row that stays closed
    /// because the window could not open it is the truth.
    fn reopen(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let row = self.page_facts(page_id)?;
        let locator = chapter_locator(&row);
        if let Some(locator) = &locator {
            if let Some(answer) = self.focus_chapter_view(page_id, &row, locator)? {
                return Ok(answer);
            }
        } else {
            self.kick_capture(page_id, &row.url, false);
        }
        let inventory = self.windows()?.clone();
        match inventory.decide(page_id, &row.url) {
            Decision::Focus { window, target_id } => {
                inventory
                    .deliver(&window, &focus_frame(page_id, &target_id))
                    .map_err(|e| format!("window {window}: {e}"))?;
                Ok(json!({
                    "page_id": page_id,
                    "action": "focus",
                    "window": window,
                    "target_id": target_id,
                }))
            }
            Decision::Open { window, url } => {
                let frame = json!({ "verb": "/tab_open", "window": window, "page_id": page_id, "url": url });
                inventory
                    .deliver(&window, &frame.to_string())
                    .map_err(|e| format!("window {window}: {e}"))?;
                Ok(json!({
                    "page_id": page_id,
                    "action": "open",
                    "window": window,
                    "url": url,
                }))
            }
            Decision::Detached => Err(format!(
                "page {page_id} has no window and no url: start one with `skiffd window <url>`"
            )),
        }
    }

    /// A chapter/bookmark row under a document root names a locator in its fragment. Clicking it
    /// should raise a live view of that book and jump to the locator rather than opening another tab.
    fn focus_chapter_view(
        &mut self,
        page_id: u64,
        row: &Page,
        locator: &str,
    ) -> Result<Option<Value>, String> {
        let root_id = row.parent_id;
        if root_id == 0 {
            return Ok(None);
        }
        let Some(root) = self
            .store
            .pages
            .get_row(&PageKey { id: root_id })
            .map_err(err)?
        else {
            return Ok(None);
        };
        if root.deleted_at != 0 || !root.target_id.is_empty() || !is_document_url(&root.url) {
            return Ok(None);
        }
        let inventory = self.windows()?.clone();
        for (k, child) in self.store.page_children(root_id).map_err(err)? {
            if child.deleted_at != 0 || child.closed_at != 0 || child.target_id.is_empty() {
                continue;
            }
            let Decision::Focus { window, target_id } = inventory.decide(k.id, "") else {
                continue;
            };
            let frame = json!({
                "verb": "/focus_page",
                "page_id": k.id,
                "target_id": target_id,
                "locator": locator,
            });
            if inventory.deliver(&window, &frame.to_string()).is_ok() {
                return Ok(Some(json!({
                    "page_id": page_id,
                    "action": "focus",
                    "window": window,
                    "target_id": target_id,
                    "view_page_id": k.id,
                    "locator": locator,
                })));
            }
        }
        Ok(None)
    }

    /// The browser process's control socket, for captures and `/exec_js` that must share its
    /// profile/session.
    fn control_socket(&self) -> Option<std::path::PathBuf> {
        let daemon = self
            .daemon_socket
            .clone()
            .or_else(|| crate::client::socket_path(&self.config, None).ok())?;
        Some(crate::exec::browser_socket(&daemon))
    }

    /// Capture a page's thumbnail, palette and markdown once, off this thread, when absent or when
    /// what is on disk was taken for another url (a row that navigated in place keeps its
    /// directory).
    ///
    /// The picture is needed for the hover preview and its `<page id>.json` for the rail's colour;
    /// doing it on the row's activation (and on save, and via `/shot` on hover) keeps a new page's
    /// appearance from starting a headless process by itself.
    fn kick_capture(&self, page_id: u64, url: &str, fill_title: bool) {
        // One capture per page and url: the hidden render decides both thumbnail and whether the
        // page's page-profile rule asks for markdown. A captured row without index.md is a page
        // whose rule said no md; reopening must not re-render it every time. A row that navigated
        // in place keeps its page directory, so file presence alone is not the check — the
        // metadata url is (pages::captured_for).
        if crate::pages::captured_for(&self.data_dir, page_id, url) {
            return;
        }
        let Ok(mut running) = self.capturing.lock() else {
            return;
        };
        if !running.insert(page_id) {
            return;
        }
        // A row that navigated to a new url keeps the old capture files in the same directory: drop
        // the stale markdown and image folder before the new capture lands.
        if !crate::pages::md_ready(&self.data_dir, page_id, url) {
            let _ = std::fs::remove_file(crate::pages::md_path(&self.data_dir, page_id));
            let _ = std::fs::remove_dir_all(crate::pages::assets_dir(&self.data_dir, page_id));
        }
        // Background captures speak through the bottom bar. The message travels the window lease
        // like any other daemon frame; with no window alive, broadcasting is a no-op.
        let announce = |text: &str| {
            if let Some(inventory) = self.inventory.as_ref() {
                inventory.broadcast(&json!({ "verb": "/message", "text": text }).to_string());
            }
        };
        announce("generating thumbnail…");
        let capturing = Arc::clone(&self.capturing);
        let data_dir = self.data_dir.clone();
        let url = url.to_string();
        let control = self.control_socket();
        let config = self.config.clone();
        let inventory = self.inventory.clone();
        std::thread::spawn(move || {
            let out = crate::pages::thumb_path(&data_dir, page_id);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match crate::save::capture(&url, &out, control.as_deref(), Some(page_id)) {
                Ok(got) => {
                    // The palette (background + colours) and the page title land in index.yaml;
                    // the markdown worker merges url/collected_at into the same file.
                    let got_title = got
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|title| !title.is_empty())
                        .map(str::to_string);
                    let background = got
                        .get("background")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let colors: Vec<String> = got
                        .get("colors")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let update = crate::pages::MetaUpdate {
                        title: got_title.clone(),
                        url: Some(url.clone()),
                        background: Some(background.clone()),
                        colors: Some(colors.clone()),
                        ..crate::pages::MetaUpdate::default()
                    };
                    if let Err(why) = crate::pages::merge_meta(&data_dir, page_id, update) {
                        eprintln!("skiffd: page meta not stored: {why}");
                    }
                    if fill_title
                        && let Some(title) = got_title
                        && let Ok(socket) = crate::client::socket_path(&config, None)
                    {
                        let request = json!({
                            "verb": "/page_title",
                            "page_id": page_id,
                            "title": title,
                        })
                        .to_string();
                        if let Err(why) = crate::client::call(&socket, &request) {
                            eprintln!("skiffd: thumbnail title not stored: {why}");
                        }
                    }
                    // The capture is on disk (`thumbnail.webp` + `index.yaml`): tell the event log
                    // so extensions can react (the same `captured` fact the rail's hover reads).
                    if let Ok(socket) = crate::client::socket_path(&config, None) {
                        let request = json!({
                            "verb": "/page_event",
                            "kind": "skiff:thumbnail_ready",
                            "page_id": page_id,
                            "extra": {
                                "path": out.to_string_lossy(),
                                "background": background,
                                "colors": colors,
                            },
                        })
                        .to_string();
                        if let Err(why) = crate::client::call(&socket, &request) {
                            eprintln!("skiffd: thumbnail event not recorded: {why}");
                        }
                    }
                    if let Some(inventory) = inventory.as_ref() {
                        inventory.broadcast(
                            &json!({ "verb": "/message", "text": "thumbnail saved" }).to_string(),
                        );
                    }
                }
                Err(why) => {
                    eprintln!("skiffd: thumbnail not taken: {why}");
                    if let Some(inventory) = inventory.as_ref() {
                        inventory.broadcast(
                            &json!({ "verb": "/message", "text": "thumbnail failed" }).to_string(),
                        );
                    }
                }
            }
            if let Ok(mut running) = capturing.lock() {
                running.remove(&page_id);
            }
        });
    }

    /// Hover fallback: make the page's thumbnail once if needed and answer it as a data URL.
    fn shot(&mut self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let row = self.page_facts(page_id)?;
        let out = crate::pages::thumb_path(&self.data_dir, page_id);
        if !crate::pages::captured_for(&self.data_dir, page_id, &row.url) {
            // Never render while holding the dispatcher lock: that lock is the one every other
            // window reports through, and a 15 s capture under it freezes the reader's windows.
            self.kick_capture(page_id, &row.url, false);
            return Err("thumbnail not ready".into());
        }
        let bytes = std::fs::read(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        Ok(json!({
            "data": format!("data:image/webp;base64,{}", base64(&bytes)),
        }))
    }

    /// The palette from the page's `index.yaml` (`<data>/pages/<id>/index.yaml`), if it exists.
    fn page_palette(&self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let meta = crate::pages::read_meta(&self.data_dir, page_id);
        if meta.background.is_empty() && meta.colors.is_empty() {
            return Ok(json!({ "ok": true, "page_id": page_id, "colors": [] }));
        }
        let pal = crate::pages::palette_json(&meta);
        Ok(json!({
            "ok": true,
            "page_id": page_id,
            "background": pal.get("background").cloned().unwrap_or(Value::Null),
            "colors": pal.get("colors").cloned().unwrap_or_else(|| json!([])),
        }))
    }

    /// The thumbnail that is already on disk, as a data URL. Missing means empty — a hover must not
    /// start a render by itself; `/shot` is the verb that does.
    fn thumb(&self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let path = crate::pages::thumb_path(&self.data_dir, page_id);
        let data = match std::fs::read(&path) {
            Ok(bytes) => format!("data:image/webp;base64,{}", base64(&bytes)),
            Err(_) => String::new(),
        };
        Ok(json!({ "ok": true, "page_id": page_id, "data": data }))
    }

    /// Whether a page has captured markdown, and the path the browser hands the reader.
    ///
    /// `page_id` may be 0 when only a url is known (a link opened in a new tab): the row is looked up
    /// by url first. `md` is true only when `index.md` exists AND `index.yaml`'s url has the same
    /// base as the row's url (a row that navigated keeps its directory, so the url is the check).
    fn page_md_info(&self, req: &Value) -> Result<Value, String> {
        let mut page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .filter(|id| *id != 0);
        let mut url = req
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if page_id.is_none()
            && !url.is_empty()
            && let Some(inst) = self.current_instance()?
            && let Some(key) = self.store.page_by_url(inst, &url).map_err(err)?
        {
            page_id = Some(key.id);
        }
        let Some(page_id) = page_id else {
            return Ok(json!({ "ok": true, "page_id": 0, "md": false }));
        };
        let row = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?;
        if url.is_empty() {
            url = row.as_ref().map(|p| p.url.clone()).unwrap_or_default();
        }
        let meta = crate::pages::read_meta(&self.data_dir, page_id);
        let md = crate::pages::md_ready(&self.data_dir, page_id, &url);
        let title = if !meta.title.is_empty() {
            meta.title.clone()
        } else {
            row.as_ref().map(|p| p.title.clone()).unwrap_or_default()
        };
        let doc_url = if !meta.url.is_empty() {
            meta.url.clone()
        } else {
            url.clone()
        };
        let path = crate::pages::md_path(&self.data_dir, page_id);
        Ok(json!({
            "ok": true,
            "page_id": page_id,
            "md": md,
            "path": path.to_string_lossy(),
            "title": title,
            "url": doc_url,
        }))
    }

    /// The hidden collector's markdown payload. Image downloads can take seconds, so the write runs
    /// off the dispatcher: the browser's channel gets its answer as soon as the text is received.
    fn page_md_capture(&self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .filter(|id| *id != 0)
            .ok_or("page_id required")?;
        let url = req
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = req
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let markdown = req
            .get("markdown")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if markdown.trim().is_empty() {
            return Err("empty markdown".into());
        }
        if markdown.len() > 2_000_000 {
            return Err("markdown too large".into());
        }
        let assets: Vec<String> = req
            .get("assets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let data_dir = self.data_dir.clone();
        let proxy = self.rss_proxy();
        let socket = self
            .daemon_socket
            .clone()
            .or_else(|| crate::client::socket_path(&self.config, None).ok());
        let assets_len = assets.len();
        std::thread::spawn(move || {
            match crate::pages::save_capture_md(
                &data_dir,
                page_id,
                &url,
                &title,
                &markdown,
                &assets,
                proxy.as_deref(),
            ) {
                Ok(bytes) => {
                    // `index.md` is on disk (its images backfill in the background): report the
                    // conversion so extensions see the artifact without polling the file.
                    if let Some(socket) = socket {
                        let path = crate::pages::md_path(&data_dir, page_id);
                        let request = json!({
                            "verb": "/page_event",
                            "kind": "skiff:md_ready",
                            "page_id": page_id,
                            "extra": {
                                "path": path.to_string_lossy(),
                                "bytes": bytes,
                                "assets": assets_len,
                            },
                        })
                        .to_string();
                        if let Err(why) = crate::client::call(&socket, &request) {
                            eprintln!("skiffd: md event not recorded: {why}");
                        }
                    }
                }
                Err(why) => eprintln!("skiffd: page {page_id} markdown not stored: {why}"),
            }
        });
        Ok(json!({ "queued": true }))
    }

    /// Append one event whose snapshot is the house page shape plus caller fields: the same
    /// `{kind, page_id, ctx, url, title}` head page events carry, with `extra`'s keys merged in.
    /// The capture workers report over the socket when a thumbnail or markdown lands; keeping the
    /// snapshot construction here means the row's ctx/url/title are read under the dispatcher lock.
    pub fn emit_page_event(
        &mut self,
        kind: &str,
        page_id: u64,
        row: &skiff_store::Page,
        extra: Option<&Value>,
    ) -> Result<u64, String> {
        let ctx = self
            .store
            .instances
            .get_row(&skiff_store::InstanceKey { id: row.instance_id })
            .map_err(err)?
            .map(|i| i.profile)
            .unwrap_or_default();
        let mut args = serde_json::Map::new();
        args.insert("kind".into(), json!(kind));
        args.insert("page_id".into(), json!(page_id));
        args.insert("ctx".into(), json!(ctx));
        args.insert("url".into(), json!(row.url));
        args.insert("title".into(), json!(row.title));
        if let Some(extra) = extra.and_then(Value::as_object) {
            for (key, value) in extra {
                args.insert(key.clone(), value.clone());
            }
        }
        self.host_emit_event(kind, Value::Object(args).to_string(), now_ms())
    }

    /// The socket door for [`Self::emit_page_event`]: `{kind, page_id, extra}`.
    fn page_event(&mut self, req: &Value) -> Result<Value, String> {
        let kind = req
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
            .ok_or("kind required")?;
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let row = self.page_facts(page_id)?;
        let id = self.emit_page_event(kind, page_id, &row, req.get("extra"))?;
        Ok(json!({ "ok": true, "event_id": id }))
    }

    /// `m`'s chosen directory: copy the page's `index.md` and `assets/` there.
    fn page_md_save_as(&self, req: &Value) -> Result<Value, String> {
        let page_id = req
            .get("page_id")
            .and_then(Value::as_u64)
            .ok_or("page_id required")?;
        let dest = req
            .get("dir")
            .and_then(Value::as_str)
            .ok_or("dir required")?;
        let files = crate::pages::save_as(&self.data_dir, page_id, std::path::Path::new(dest))?;
        if let Ok(inventory) = self.windows() {
            inventory.broadcast(
                &json!({ "verb": "/message", "text": format!("saved → {dest}") }).to_string(),
            );
        }
        Ok(json!({ "page_id": page_id, "dir": dest, "files": files }))
    }

    /// The row the two verbs route on: its url, its target, whether it is closed.
    fn page_facts(&self, page_id: u64) -> Result<Page, String> {
        let row = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
            .ok_or(format!("no page {page_id}"))?;
        if row.deleted_at != 0 {
            return Err(format!("page {page_id} is deleted"));
        }
        Ok(row)
    }
}

/// The request that raises a window and activates one tab. A frame is an ordinary request — the window
/// hands it to the same dispatcher a page's verb goes through — so this is only a shape, kept here so
/// the daemon and the window cannot drift.
fn focus_frame(page_id: u64, target_id: &str) -> String {
    json!({ "verb": "/focus_page", "page_id": page_id, "target_id": target_id }).to_string()
}

/// The locator a chapter/bookmark row carries in its url fragment (`… #skiff=<locator>`), for rows
/// that have no browser target and hang under a document root.
fn chapter_locator(row: &Page) -> Option<String> {
    if !row.target_id.is_empty() || row.parent_id == 0 {
        return None;
    }
    let at = row.url.find("#skiff=")?;
    let rest = &row.url[at + "#skiff=".len()..];
    let locator = rest.split('&').next().unwrap_or(rest);
    if locator.is_empty() {
        None
    } else {
        Some(locator.to_string())
    }
}

/// Minimal base64 for `/shot`'s data URL (the thumbnail is a few KB; no dependency needed).
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ================= the other surfaces' reads =================

impl Verbs {
    /// Event-log rows a hosted extension session pulls from its own cursor. The session task holds
    /// the std lock only for this read, then releases it before any pipe await.
    pub fn host_events_since(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<Vec<(u64, String, String, u64)>, String> {
        self.store
            .events_since(cursor, limit)
            .map(|rows| {
                rows.into_iter()
                    .map(|(id, e)| (id, e.kind, e.args, e.at))
                    .collect()
            })
            .map_err(err)
    }

    /// The event log's head id (the snapshot point for a fresh extension session).
    pub fn host_event_head(&self) -> Result<u64, String> {
        self.store.event_head().map_err(err)
    }

    /// Enabled extension-hook rows (ns 18) — what the host turns into `Decl`s. Called at host
    /// start and on the host's reload tick, so a console `/hook_set` takes effect without a
    /// daemon restart.
    pub fn extension_rows(&self) -> Result<Vec<skiff_store::Extension>, String> {
        Ok(self
            .store
            .extensions_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, e)| e)
            .filter(|e| e.enabled != 0)
            .collect())
    }

    /// Emit one event row into the log (used by extension asks). Returns the row id.
    pub fn host_emit_event(&mut self, kind: &str, args: String, at: u64) -> Result<u64, String> {
        let id = self.store.emit_event(kind, args, at).map_err(err)?;
        self.publish_delta();
        Ok(id)
    }

    /// The event log's newest `tail` rows, plus its head id.
    fn events(&mut self, req: &Value) -> Result<Value, String> {
        let head = self.store.event_head().map_err(err)?;
        let (from, take) = match req.get("cursor").and_then(Value::as_u64) {
            Some(cursor) => {
                let limit = req
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(50)
                    .min(500) as usize;
                (cursor, limit)
            }
            None => {
                let tail = req
                    .get("tail")
                    .and_then(Value::as_u64)
                    .unwrap_or(50)
                    .min(500) as usize;
                (head.saturating_sub(tail as u64), tail)
            }
        };
        let rows: Vec<Value> = self
            .store
            .events_since(from, take)
            .map_err(err)?
            .into_iter()
            .map(|(id, e)| {
                // `args` is the self-describing snapshot the emit site recorded; a producer that wrote a
                // bare string stays a string.
                let args = serde_json::from_str::<Value>(&e.args).unwrap_or(json!(e.args));
                json!({ "id": id, "kind": e.kind, "args": args, "at": e.at })
            })
            .collect();
        Ok(json!({ "events": rows, "head": head }))
    }

    /// `/open {url, page_id?}`: ask the window holding the console (else the first registered window)
    /// to open the url as a tab. The daemon does not make windows; it routes to the browser process
    /// that registered one (ADR-0002). The same verb is reachable from the socket and HTTP.
    fn open(&mut self, req: &Value) -> Result<Value, String> {
        let url = req
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .ok_or("/open needs a url")?
            .to_string();
        let page_id = req.get("page_id").and_then(Value::as_u64);
        let inventory = self.windows()?;
        let windows = inventory.windows();
        let target = windows
            .iter()
            .find(|w| w.console)
            .or_else(|| windows.first())
            .ok_or("no window is registered: open a window first")?;
        let mut frame = json!({ "verb": "/tab_open", "window": target.id, "url": url });
        if let Some(id) = page_id {
            frame["page_id"] = json!(id);
        }
        inventory
            .deliver(&target.id, &frame.to_string())
            .map_err(|e| format!("window {}: {e}", target.id))?;
        Ok(json!({ "url": url, "window": target.id }))
    }

    fn modifier_list(&self) -> Result<Value, String> {
        let modifiers: Vec<Value> = self
            .store
            .modifiers_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, m)| {
                let rule = crate::rules::MatchRule::parse(&m.matches).unwrap_or_default();
                json!({
                    "id": k.id,
                    "name": m.name,
                    "domain": rule.domain,
                    "selector": rule.selector,
                    "text": rule.text,
                    "code": m.code,
                    "enabled": m.enabled,
                    "updated_at": m.updated_at,
                })
            })
            .collect();
        Ok(json!({ "modifiers": modifiers }))
    }

    fn profile_list(&self) -> Result<Value, String> {
        let profiles: Vec<Value> = self
            .store
            .profiles_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, p)| {
                let parsed = crate::rules::parse_profile_matches(&p.matches).unwrap_or_default();
                let rule = parsed.rule;
                json!({
                    "id": k.id,
                    "name": p.name,
                    "domain": rule.domain,
                    "selector": rule.selector,
                    "text": rule.text,
                    "theme": p.theme,
                    "style": p.style,
                    "font_size": p.font_size,
                    "margin": parsed.margin,
                    "generate_md": parsed.generate_md,
                    "enabled": p.enabled,
                    "updated_at": p.updated_at,
                })
            })
            .collect();
        Ok(json!({ "profiles": profiles }))
    }

    fn proxy_list(&self) -> Result<Value, String> {
        let rules: Vec<Value> = self
            .store
            .proxy_rules_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, r)| {
                json!({
                    "id": k.id,
                    "name": r.name,
                    "domain": r.domain,
                    "proxy": r.proxy,
                    "enabled": r.enabled,
                    "updated_at": r.updated_at,
                })
            })
            .collect();
        Ok(json!({ "proxies": rules }))
    }

    fn hook_list(&self) -> Result<Value, String> {
        let hooks: Vec<Value> = self
            .store
            .extensions_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, e)| {
                let rule = crate::rules::MatchRule::parse(&e.condition).unwrap_or_default();
                json!({
                    "id": k.id,
                    "name": e.name,
                    "cmd": e.cmd,
                    "url": e.url,
                    "on": e.on,
                    "idle_ttl": e.idle_ttl,
                    "resident": e.resident,
                    "enabled": e.enabled,
                    "domain": rule.domain,
                    "selector": rule.selector,
                    "text": rule.text,
                    "updated_at": e.updated_at,
                })
            })
            .collect();
        Ok(json!({ "hooks": hooks }))
    }

    fn adblock_list(&self) -> Result<Value, String> {
        let rules: Vec<Value> = self
            .store
            .ad_rules_all()
            .map_err(err)?
            .into_iter()
            .map(|(k, r)| {
                json!({ "id": k.id, "filter": r.filter, "note": r.note, "enabled": r.enabled, "updated_at": r.updated_at })
            })
            .collect();
        Ok(json!({ "rules": rules, "file": crate::config::adblock_filters() }))
    }

    /// The effective keymap for the `?` overlay: defaults from `skiff-keys` with the config's
    /// `keybindings` overrides folded in.
    fn keymap(&self) -> Result<Value, String> {
        let overrides = self
            .config
            .get("keybindings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        Ok(skiff_keys::effective_json(&overrides))
    }

    /// Save a link: one row in the store, then a title and a picture from the collector child.
    ///
    /// This is mudra's `collect`, and it is the flow that makes a browser a place links live rather than a
    /// place they get read. The row is written before anything is rendered, so a slow page still means a
    /// saved link.
    fn collect_link(&mut self, request: &Value) -> Result<Value, String> {
        let url = request.get("url").and_then(Value::as_str).unwrap_or("");
        let title = request.get("title").and_then(Value::as_str);
        let no_thumb = request
            .get("no_thumb")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ctx = request.get("ctx").and_then(Value::as_str);
        let data_dir = self.data_dir.clone();
        let control = self.control_socket();
        // File the row now (no capture under the dispatcher lock), then let the capture thread
        // fill the thumbnail/palette. The caller gets the row id immediately.
        let answer = crate::save::save(
            &mut self.store,
            &data_dir,
            url,
            title,
            true,
            ctx,
            control.as_deref(),
        )?;
        if !no_thumb && let Some(page_id) = answer.get("page_id").and_then(Value::as_u64) {
            let url = answer.get("url").and_then(Value::as_str).unwrap_or(url);
            let fill_title = answer
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .is_empty();
            self.kick_capture(page_id, url, fill_title);
        }
        Ok(answer)
    }

    /// The extraction rules for `url`: defaults, the config file, then the store's rows (see
    /// `extract::rules_for`). The page asks for these before it converts, because the store is not its to
    /// read and the DOM is not this side's to see.
    fn extract_for(&self, request: &Value) -> Result<Value, String> {
        let url = request.get("url").and_then(Value::as_str).unwrap_or("");
        let rows: Vec<skiff_store::ExtractRule> = self
            .store
            .extract_rules_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, row)| row)
            .collect();
        let hooks: Vec<skiff_store::ExtractHook> = self
            .store
            .extract_hooks_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, hook)| hook)
            .collect();
        let pipeline = crate::extract::pipeline_for(&self.config, url, &rows, &hooks);
        Ok(json!({
            "ok": true,
            "url": url,
            "rules": crate::extract::rules_for(&self.config, url, &rows),
            "pipeline": pipeline,
        }))
    }

    /// Write one page as markdown under `<data>/md` and answer where it landed.
    ///
    /// `markdown` is the page's own conversion — this side never parses HTML. The answer carries both the
    /// absolute path and a `display` field short enough for a status line.
    fn export_md(&self, request: &Value) -> Result<Value, String> {
        let url = request
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let title = request.get("title").and_then(Value::as_str).unwrap_or("");
        let markdown = request
            .get("markdown")
            .and_then(Value::as_str)
            .unwrap_or("");
        if markdown.trim().is_empty() {
            return Err("export: empty markdown".into());
        }
        // Inline export (`md --stdout`): the markdown goes back to the caller instead of a file.
        if request
            .get("inline")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(json!({
                "ok": true,
                "inline": true,
                "url": url,
                "title": title,
                "markdown": markdown,
            }));
        }
        let meta = request.get("meta").cloned().unwrap_or(Value::Null);
        // The name comes from the rules if the page passed them back, else the title names the file.
        let pattern = request
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("{title}");
        let (path, display) =
            crate::export::write(&self.data_dir, url, title, markdown, &meta, pattern)?;
        Ok(json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "display": display,
            "bytes": markdown.len(),
        }))
    }

    fn extract_rule_ls(&self) -> Result<Value, String> {
        let hooks: std::collections::HashMap<String, skiff_store::ExtractHook> = self
            .store
            .extract_hooks_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, hook)| (hook.key.clone(), hook))
            .collect();
        let rows: Vec<Value> = self
            .store
            .extract_rules_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, r)| {
                let hook = hooks.get(&r.key);
                let condition = hook
                    .map(|h| h.matcher.as_str())
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                let source = hook.map(|h| h.source.clone()).unwrap_or_default();
                json!({
                    "key": r.key, "template": r.template, "content": r.content,
                    "drop": r.drop, "minWidth": r.min_width, "images": r.images,
                    "links": r.links, "meta": r.meta, "h1": r.h1 != 0,
                    "filename": r.filename, "enabled": r.enabled != 0,
                    "match": condition, "source": source,
                    "updated_at": r.updated_at,
                })
            })
            .collect();
        Ok(json!({ "rules": rows }))
    }

    /// Every extension-facing key: where it lives in `config.kdl`, the control to draw for it (decided by
    /// the key, not by the caller), the value in force, and the override if a person set one.
    fn setting_ls(&self) -> Result<Value, String> {
        let overridden: std::collections::BTreeMap<String, String> = self
            .store
            .settings_all()
            .map_err(err)?
            .into_iter()
            .map(|(_, r)| (r.key, r.value))
            .collect();
        let rows: Vec<Value> = crate::config::key_infos()
            .into_iter()
            .map(|info| {
                let stored = overridden.get(info.key).cloned().unwrap_or_default();
                let in_force = match self.config.get(info.key) {
                    Some(v) if v.is_string() => json!(v.as_str().unwrap_or_default()),
                    Some(v) => json!(v.to_string()),
                    None => Value::Null,
                };
                let (min, max, step) = match crate::config::range_of(info.key) {
                    Some((min, max, step)) => (json!(min), json!(max), json!(step)),
                    None => (Value::Null, Value::Null, Value::Null),
                };
                let options = crate::config::choices_of(info.key)
                    .map(|values| json!(values))
                    .or_else(|| {
                        crate::config::bool_labels_of(info.key).map(|(off, on)| json!([off, on]))
                    })
                    .unwrap_or(Value::Null);
                json!({
                    "group": info.group,
                    "groupLabel": crate::config::group_label_of(info.group),
                    "groupHelp": crate::config::group_help_of(info.group),
                    "name": info.name,
                    "label": crate::config::label_of(info.key),
                    "key": info.key,
                    "control": crate::config::control_of(info.key),
                    "min": min,
                    "max": max,
                    "step": step,
                    "options": options,
                    "help": crate::config::help_of(info.key),
                    "value": in_force,
                    "override": if stored.is_empty() { Value::Null } else { json!(stored) },
                })
            })
            .collect();
        Ok(json!({ "settings": rows }))
    }
}

// ================= the browser reporting its own pages =================

impl Verbs {
    /// The instance row for this process: created on first use, because a process that has opened no
    /// page has nothing to say about instances.
    fn instance(&mut self) -> Result<u32, String> {
        if let Some(id) = self.instance {
            return Ok(id);
        }
        let ctx = crate::verbs::ctx_name(&self.store).unwrap_or_else(|_| "inbox".to_string());
        let key = self.store.config_row(&ctx).map_err(err)?;
        let pid = std::process::id();
        let key = self
            .store
            .launch_started(Some(&key), &ctx, 0, pid, None, None)
            .map_err(err)?;
        self.instance = Some(key.id);
        Ok(key.id)
    }

    fn page_open(&mut self, req: &Value) -> Result<Value, String> {
        let inst = self.instance()?;
        let target_id = req
            .get("target_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = req
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if url.is_empty() || url == "about:blank" {
            return Ok(json!({ "skipped": "no url yet" }));
        }
        let base = url_base(&url).to_string();
        let doc = is_document_url(&base);
        let mut prefer = req.get("page_id").and_then(Value::as_u64);
        let opener_id = req
            .get("opener_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let incoming_title = req
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if doc {
            // The document root is one row per document (ADR-0012): no browser target, never a
            // live view, and not a pin. The reader keeps the root single itself (`doc_root_by_url`),
            // so the row is an ordinary index entry: live while a view of the document is open,
            // closed with the last view, closable and deletable like any other row.
            let root = match self.store.doc_root_by_url(inst, &base).map_err(err)? {
                Some((k, mut p)) => {
                    // A root the old auto-pin left pinned is released here: the pin was the dedupe
                    // identity and nothing in the UI could set a pin on a root, so a pinned root is
                    // that leftover, not a reader's mark.
                    if self.store.page_state(k.id).map_err(err)?.is_pinned() {
                        self.store.set_pinned(k.id, false, now_ms()).map_err(err)?;
                    }
                    // The root closes with its last view; opening the document revives it.
                    if self.store.reopen_doc_root(&k, now_ms()).map_err(err)? {
                        p.closed_at = 0;
                    }
                    (k, p)
                }
                None => {
                    let title = if incoming_title.trim().is_empty() {
                        doc_title(&base)
                    } else {
                        incoming_title.clone()
                    };
                    let k = self
                        .store
                        .insert_doc_root(inst, &base, &title, now_ms())
                        .map_err(err)?;
                    let p = self
                        .store
                        .pages
                        .get_row(&k)
                        .map_err(err)?
                        .ok_or("document root vanished")?;
                    (k, p)
                }
            };
            let root_id = root.0.id;
            // `prefer` only names a view row of this root; a click on the root row or a chapter row
            // reopens the book as a new view rather than binding that row to a browser target.
            if let Some(pid) = prefer {
                let is_view = self
                    .store
                    .pages
                    .get_row(&PageKey { id: pid })
                    .map_err(err)?
                    .is_some_and(|p| {
                        p.deleted_at == 0 && !p.target_id.is_empty() && p.parent_id == root_id
                    });
                if !is_view {
                    prefer = None;
                }
            }
            let title = if incoming_title.trim().is_empty() {
                root.1.title.clone()
            } else {
                incoming_title
            };
            let info = TargetInfo {
                target_id,
                url: base,
                title,
                opener_id: String::new(),
            };
            let (k, mode) = self
                .store
                .upsert_target(inst, &info, now_ms(), true, prefer)
                .map_err(err)?;
            if k.id != root_id {
                let attached = self
                    .store
                    .pages
                    .get_row(&k)
                    .map_err(err)?
                    .is_some_and(|p| p.parent_id == root_id);
                if !attached {
                    self.store.set_parent(k.id, root_id).map_err(err)?;
                }
            }
            return Ok(json!({
                "page_id": k.id,
                "root_id": root_id,
                "mode": format!("{mode:?}"),
            }));
        }

        // One url is one row in this context, whatever its pin: a landing on a url whose identity
        // row is closed takes that row over — the tab's previous row closes (the tab left it) and
        // the existing row revives under its own id. A live row elsewhere is the browser's
        // navigation redirect (`on_before_browse` focuses that tab); one that still reaches here on
        // another target keeps its own row, a row belongs to one pane at a time. A row named by the
        // same url (`/reopen`, a reload) stays the named row; the click's row wins.
        let ts = now_ms();
        if let Some(id) = self.store.page_by_url(inst, &url).map_err(err)? {
            let same_identity = prefer == Some(id.id);
            let prefer_same_url = match prefer {
                Some(pid) => self
                    .store
                    .pages
                    .get_row(&PageKey { id: pid })
                    .map_err(err)?
                    .is_some_and(|p| url_base(&p.url) == base),
                None => false,
            };
            let target_closed = self
                .store
                .pages
                .get_row(&id)
                .map_err(err)?
                .is_some_and(|p| p.closed_at != 0);
            if !same_identity && !prefer_same_url && (target_closed || prefer.is_none()) {
                if let Some(pid) = prefer
                    && let Some(previous) =
                        self.store.pages.get_row(&PageKey { id: pid }).map_err(err)?
                    && previous.deleted_at == 0
                    && previous.closed_at == 0
                {
                    self.store
                        .close_page_unread(&PageKey { id: pid }, ts)
                        .map_err(err)?;
                    self.close_doc_root_if_idle(previous.parent_id, pid)?;
                }
                prefer = Some(id.id);
            }
        }

        // The page a window was *told* to open (`/reopen`): the arriving target belongs to that row, so
        // it revives rather than becoming a second row for the same url. `prefer` outranks a url match
        // inside the store, which is what makes the click's row the one that lights up.
        let info = TargetInfo {
            target_id,
            url: url.clone(),
            title: incoming_title.clone(),
            opener_id: opener_id.clone(),
        };
        let (k, mode) = self
            .store
            .upsert_target(inst, &info, ts, true, prefer)
            .map_err(err)?;
        // A row that used to be a document view and has navigated to a normal page leaves the book
        // subtree (the root stays; this tab is no longer showing the book). A book whose last view
        // just left closes its root entry.
        if let Some(row) = self.store.pages.get_row(&k).map_err(err)?
            && row.parent_id != 0
            && let Some(parent) = self
                .store
                .pages
                .get_row(&PageKey { id: row.parent_id })
                .map_err(err)?
            && parent.target_id.is_empty()
            && is_document_url(&parent.url)
        {
            self.store.set_parent(k.id, 0).map_err(err)?;
            if is_doc_root(&parent) {
                self.close_doc_root_if_idle(row.parent_id, k.id)?;
            }
        }
        // Child page: the page whose tab opened this one is its parent (the page-index tree's
        // `parent_id`). Set only once, so a row's existing parent never moves. Mudra got this from
        // CDP's openerId; the browser process passes the opener target explicitly.
        if !opener_id.is_empty()
            && let Some((parent, _)) = self.store.page_by_target(&opener_id).map_err(err)?
        {
            self.store.set_parent_once(&k, &parent).map_err(err)?;
        }
        // Opening a page captures it once in the background (thumbnail + palette + markdown): the
        // next time the row is opened the stored markdown is shown instead (`view_url_for`).
        let fetchable = url.starts_with("http://") || url.starts_with("https://");
        if fetchable {
            self.kick_capture(k.id, &url, incoming_title.trim().is_empty());
        }
        Ok(json!({ "page_id": k.id, "mode": format!("{mode:?}") }))
    }

    /// A title arriving for a page that is already a row. The browser knows the title before it
    /// knows anything else, so this must work without a url: the row is found by id. `observe` stays
    /// false -- a title is metadata, not a page-open.
    ///
    /// The browser process knows the id from the `/page_open` answer it stored on the pane; a page
    /// with no row (the console itself, `about:blank`) reports no id and this says nothing.
    fn page_title(&mut self, req: &Value) -> Result<Value, String> {
        let Some(page_id) = req
            .get("page_id")
            .and_then(Value::as_u64)
            .filter(|id| *id != 0)
        else {
            return Ok(json!({ "skipped": "no page id" }));
        };
        let title = req.get("title").and_then(Value::as_str).unwrap_or("");
        if title.is_empty() {
            return Ok(json!({ "page_id": page_id, "skipped": "empty title" }));
        }
        let Some(row) = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?
        else {
            return Ok(json!({ "skipped": "no row", "page_id": page_id }));
        };
        self.store.set_page_title(page_id, title).map_err(err)?;
        // A view row moving to the document's own title moves its root too: the root is the one
        // index entry a book has, and the reader's title is the book title.
        if row.parent_id != 0
            && let Some(parent) = self
                .store
                .pages
                .get_row(&PageKey { id: row.parent_id })
                .map_err(err)?
            && parent.target_id.is_empty()
            && is_document_url(&parent.url)
        {
            self.store
                .set_page_title(row.parent_id, title)
                .map_err(err)?;
        }
        Ok(json!({ "page_id": page_id }))
    }

    /// Close the row a browser just closed, by its id. The window reports the id it stored from
    /// `/page_open`; closing the console tab has no row and is a no-op here.
    fn page_close(&mut self, req: &Value) -> Result<Value, String> {
        let Some(page_id) = req
            .get("page_id")
            .and_then(Value::as_u64)
            .filter(|id| *id != 0)
        else {
            return Ok(json!({ "skipped": "no page id" }));
        };
        let ts = now_ms();
        let before = self
            .store
            .pages
            .get_row(&PageKey { id: page_id })
            .map_err(err)?;
        // Capital Z closes, marks unread and goes back to the index; lowercase z/:q and the index
        // square report `mark_read: true`. A missing field (older browsers, on_before_close) leaves
        // the read mark as it was.
        let mark_read = req
            .get("mark_read")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mark_unread = req
            .get("mark_unread")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let detach = req.get("detach").and_then(Value::as_bool).unwrap_or(false);
        let closed = if mark_read {
            self.store
                .close_page(&PageKey { id: page_id }, ts)
                .map_err(err)?
                .is_some()
        } else if mark_unread {
            self.store
                .close_page_as_unread(&PageKey { id: page_id }, ts)
                .map_err(err)?
                .is_some()
        } else {
            self.store
                .close_page_unread(&PageKey { id: page_id }, ts)
                .map_err(err)?
                .is_some()
        };
        if detach {
            self.store
                .clear_target_id(&PageKey { id: page_id })
                .map_err(err)?;
        }
        // A book's view closed: when it was the last open view, the book's root row closes with it
        // (`z` on the reader tab leaves a closed book entry, which the index can delete).
        if closed
            && let Some(row) = &before
        {
            self.close_doc_root_if_idle(row.parent_id, page_id)?;
        }
        Ok(json!({ "page_id": page_id, "closed": closed }))
    }
}
