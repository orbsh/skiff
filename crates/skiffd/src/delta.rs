//! The panel's incremental update: one frame per write burst, carrying only the rows that moved.
//!
//! Ported from mudrad's `delta.rs` (`docs/mudra/ADR-console-delta-push.md`): the store says which ids
//! it touched (`SkiffStore::take_touched`), and this module turns them into the same shapes
//! `/ctx_pages` and `/forest` serve, so a panel that applies the frame holds exactly what a panel
//! that re-pulled would have. Fractal's `Initialize + Update` is the rule behind it: an object
//! that has been initialized takes minimal operations (add, replace, remove), never "all data +
//! new data" again — a full re-pull costs O(total), erases what changed, and stops the receiver
//! from refreshing locally.
//!
//! Nothing here decides what a change *means* — it reads the rows back. A page id whose row left
//! the visible list is `gone`; a tag id resolves to the root it lives under and the whole subtree
//! travels, because the forest is a shape (paths, rank axes) the panel must not re-derive.

use serde_json::{json, Value};
use skiff_store::{PageKey, SkiffStore, TagKey};

use crate::verbs::{build_root, forest_rows, hidden_in, page_row};

/// One push frame: the rows a write burst moved.
#[derive(Debug, Clone, Default)]
pub struct Delta {
    /// Page rows to insert or replace, keyed by `id`.
    pub pages: Vec<Value>,
    /// Page ids that left the list (deleted, or no longer renderable).
    pub gone: Vec<u64>,
    /// Root subtrees to replace (or insert) by `id`.
    pub roots: Vec<Value>,
    /// Roots that left the forest (a deleted tag, or a broken chain).
    pub roots_gone: Vec<u32>,
}

impl Delta {
    /// A write that moved no row the console draws.
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
            && self.gone.is_empty()
            && self.roots.is_empty()
            && self.roots_gone.is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "pages": self.pages,
            "gone": self.gone,
            "roots": self.roots,
            "roots_gone": self.roots_gone,
        })
    }
}

/// Shape one burst: drain what the store touched and read those rows back.
///
/// `exclude` is the URL exclusion list: `/ctx_pages` filters on it, so a delta that skipped it would
/// insert a row the pull would never show.
pub fn build(store: &mut SkiffStore, exclude: &[String]) -> Result<Delta, String> {
    let touched = store.take_touched();
    let mut out = Delta::default();
    for id in touched.pages {
        match row_for_page(store, id)? {
            Some(row) if !hidden_in(exclude, row["url"].as_str().unwrap_or_default()) => {
                out.pages.push(row)
            }
            // Absent, deleted, orphaned, or a hidden surface: the panel must drop it if it has it,
            // and must not insert it otherwise.
            _ => out.gone.push(id),
        }
    }
    for id in touched.tags {
        let Some(root_id) = root_of(store, id)? else {
            // No live root answers for this tag: either the tag itself was the root and was deleted,
            // or its chain is broken. Name the id either way — a panel drops the root with that id
            // and does nothing when none has it.
            if !out.roots_gone.contains(&id) {
                out.roots_gone.push(id);
            }
            continue;
        };
        let Some(root) = root_subtree(store, root_id)? else {
            continue;
        };
        // One frame may touch several tags of one root: the subtree is sent once.
        if !out.roots.iter().any(|r| r["id"] == root["id"]) {
            out.roots.push(root);
        }
    }
    Ok(out)
}

/// The root a tag lives under (a root returns itself). `None` when the chain is broken or the row is
/// gone: the delta then says nothing about it and the panel keeps what it has.
fn root_of(store: &SkiffStore, tag_id: u32) -> Result<Option<u32>, String> {
    let mut id = tag_id;
    // a cycle is a broken tree, not an answer
    for _ in 0..64 {
        let Some(t) = store
            .tags
            .get_row(&TagKey { id })
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        if t.deleted != 0 {
            return Ok(None);
        }
        if t.parent_id == -1 {
            return Ok(Some(id));
        }
        id = t.parent_id as u32;
    }
    Ok(None)
}

/// The root subtree a delta carries: `Some` when `root_id` names a live root.
fn root_subtree(store: &SkiffStore, root_id: u32) -> Result<Option<Value>, String> {
    let (rows, by_parent) = forest_rows(store)?;
    Ok(rows
        .iter()
        .position(|(k, t)| k.id == root_id && t.parent_id == -1)
        .map(|i| build_root(&rows, &by_parent, i)))
}

/// The shaped row for one id, or `None` when the row is gone: deleted, absent, or orphaned from its
/// instance (which `/ctx_pages` would never list either).
fn row_for_page(store: &SkiffStore, id: u64) -> Result<Option<Value>, String> {
    let pk = PageKey { id };
    let Some(p) = store.pages.get_row(&pk).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if p.deleted_at != 0 {
        return Ok(None);
    }
    let Some(inst) = store
        .instances
        .get_row(&skiff_store::InstanceKey { id: p.instance_id })
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let tag_ids: Vec<u32> = store
        .tags_of_page(&pk)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|k| k.id)
        .collect();
    let state = store.page_state(id).map_err(|e| e.to_string())?;
    let kind = if store.feed_get(id).map_err(|e| e.to_string())?.is_some()
        || (p.parent_id != 0
            && store.feed_get(p.parent_id).map_err(|e| e.to_string())?.is_some())
    {
        "rss"
    } else {
        "web"
    };
    Ok(Some(page_row(pk, &p, &inst, tag_ids, &state, kind)))
}
