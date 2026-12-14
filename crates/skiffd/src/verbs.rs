//! The verbs: one dispatcher, more than one carrier.
//!
//! `{"verb": "…"}` in, `{"ok": …}` out. The unix socket carries that as one line in, one line out
//! (`skiff` the CLI); CEF's process messages carry the same string for the console (`skiff://panel/`).
//! Both end here on purpose: a verb must behave the same whoever asks, and a second dispatch table
//! would be a second set of bugs.
//!
//! The answer shapes are the contract — they are what the console deserialises (`crates/skiff-panel/
//! src/http.rs`) and what the CLI prints. The console's read verbs were ported from mudrad's control
//! plane with their shapes unchanged, which is why the console needed nothing but a new transport.

use serde_json::{json, Value};
use skiff_store::{Page, PageKey, SkiffStore};

/// URL prefixes the console never shows (`pages.exclude` in the config extends this).
const BUILTIN_EXCLUSIONS: &[&str] = &[
    "chrome://",
    "chrome-extension://",
    "chrome-untrusted://",
    "devtools://",
    "about:",
    "skiff://",
];

/// The dispatcher. It holds the store and the merged config, both read on CEF's UI thread — the thread
/// that opened them — so nothing here is shared across threads or locked.
pub struct Verbs {
    store: SkiffStore,
    config: Value,
}

impl Verbs {
    pub fn new(store: SkiffStore, config: Value) -> Self {
        Self { store, config }
    }

    /// Dispatch one request. A malformed request is an answer too, never a transport failure.
    pub fn dispatch(&self, request: &str) -> String {
        let answer = match serde_json::from_str::<Value>(request) {
            Ok(req) => self.answer(&req),
            Err(e) => json!({ "ok": false, "err": format!("bad request: {e}") }),
        };
        answer.to_string()
    }

    fn answer(&self, req: &Value) -> Value {
        let verb = req.get("verb").and_then(Value::as_str).unwrap_or("");
        let out = match verb {
            "status" => self.status(),
            "pages" => self.pages(limit(req)),
            // The console's boot read: the merged config, already flattened (config.kdl's
            // `console { bg }` arrives as `consoleBg`, which is what the panel's `Cfg` names).
            "/config" => Ok(json!({ "config": self.config })),
            "/forest" => self.forest(),
            "/ctx_pages" => self.ctx_pages(req),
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
        let epoch = self.store.epoch().map_err(err)?;
        let live = self.store.live_pages().map_err(err)?;
        Ok(json!({
            "epoch": epoch,
            "open_pages": live.len(),
            "ctx": ctx_name(&self.store)?,
        }))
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
    /// and offers ↻/🗑). A non-empty `q` is the Enter path: the store's page recall shapes the list.
    /// An absent `ctx` means every instance — the list is history, and closing the last window must not
    /// blank it.
    fn ctx_pages(&self, req: &Value) -> Result<Value, String> {
        let ctx = req
            .get("ctx")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        let q = req.get("q").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        let keep: Option<std::collections::HashSet<u64>> = if q.is_empty() {
            None
        } else {
            Some(
                self.store
                    .pages_by_fragment(&q)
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
                out.push(page_row(pk, &p, &inst, tag_ids, &state));
            }
        }
        Ok(json!({ "pages": out, "hidden": hidden }))
    }

    /// Built-ins plus `pages.exclude` from the merged config.
    fn exclusions(&self) -> Vec<String> {
        let mut out: Vec<String> = BUILTIN_EXCLUSIONS.iter().map(|s| (*s).to_string()).collect();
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

/// The current context's name. An empty slot is the initial state, and the initial state has a name.
pub fn ctx_name(store: &SkiffStore) -> Result<String, String> {
    let ctx = store.state_text(0).map_err(err)?;
    Ok(if ctx.is_empty() { "inbox".to_string() } else { ctx })
}

/// One live tag row per tag, in id order, plus parent → row indexes. Rows stay id-ordered (the tree's
/// own `tag_children` sorts by rank and is deliberately not used: the console re-derives what it shows).
type ForestRows = Vec<(skiff_store::TagKey, skiff_store::Tag)>;
type KidMap = std::collections::HashMap<i64, Vec<usize>>;

fn forest_rows(store: &SkiffStore) -> Result<(ForestRows, KidMap), String> {
    let mut rows: ForestRows = Vec::new();
    for k in skiff_store::all_keys(&store.tags).map_err(err)? {
        if let Some(t) = store.tags.get_row(&k).map_err(err)?
            && t.deleted == 0
        {
            rows.push((k, t));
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
        .map(|kids| kids.iter().map(|&c| build_kid(rows, by_parent, c, &path)).collect())
        .unwrap_or_default();
    json!({
        "id": k.id, "name": t.name, "alias": t.alias, "path": path,
        "rank": if t.rank == 0 { Value::Null } else { json!(t.rank) },
        "isolated": t.isolated == 1, "required": t.required == 1,
        "children": children,
    })
}

/// One root node — the wrapper `/forest` lists.
fn build_root(rows: &ForestRows, by_parent: &KidMap, i: usize) -> Value {
    let (k, t) = &rows[i];
    let children: Vec<Value> = by_parent
        .get(&(k.id as i64))
        .map(|kids| kids.iter().map(|&c| build_kid(rows, by_parent, c, &t.name)).collect())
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
fn hidden_in<S: AsRef<str>>(exclude: &[S], url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    exclude.iter().any(|p| {
        let p = p.as_ref().trim().to_ascii_lowercase();
        !p.is_empty() && u.starts_with(&p)
    })
}

/// The console's row. `title` falls back to the host: a page with no title is still recognisable by
/// where it points, and an empty row is not.
fn page_row(
    pk: PageKey,
    p: &Page,
    inst: &skiff_store::Instance,
    tag_ids: Vec<u32>,
    state: &skiff_store::PageStateBlob,
) -> Value {
    json!({
        "id": pk.id,
        "url": p.url,
        "title": if p.title.is_empty() { host_of(&p.url) } else { p.title.clone() },
        "position": p.position,
        "tag_ids": tag_ids,
        "target_id": p.target_id,
        "parent_id": p.parent_id,
        "opened_at": p.opened_at,
        "importance": state.importance,
        "urgency": state.urgency,
        "read": state.read(),
        "done_at": state.done,
        "pinned": state.is_pinned(),
        "pin_at": state.pinned,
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
