//! Lifecycle tests — the behavioral spec ported from the Python tree
//! (`mudralib/db.py` page write paths + `mudrad.py` watchers). Each test
//! demonstrates one transition contract on the real fjall engine.
//!
//! The invalidation law (SCHEMA): every state-changing transition says so
//! (true); every no-op says so (false) — a reader can tell the two apart
//! without diffing anything, and
//! never drift from the write.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use okm_core::Quant;
use skiff_store::*;

fn open_tmp() -> (tempfile::TempDir, SkiffStore) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let store = SkiffStore::open(dir.path()).expect("fjall open");
    (dir, store)
}

fn info(target: &str, url: &str, title: &str, opener: &str) -> TargetInfo {
    TargetInfo {
        target_id: target.into(),
        url: url.into(),
        title: title.into(),
        opener_id: opener.into(),
    }
}

// ================= upsert identity order =================

#[test]
fn first_sync_inserts_with_position_and_bumps_epoch_once_per_batch() {
    // Contract: a fresh batch (a) allocates ids from the counter,
    // (b) positions pages by per-instance max+1 order, (c) bumps the epoch
    // exactly once for the whole batch, not per row.
    let (_d, mut s) = open_tmp();
    let batch = vec![
        info("T1", "https://a.test", "A", ""),
        info("T2", "https://b.test", "B", ""),
    ];
    assert!(
        s.sync_targets(7, &batch, 1000, true).unwrap(),
        "a batch moves the store"
    );

    let pages = s.pages_of_instance(7, false).unwrap();
    assert_eq!(pages.len(), 2);
    let mut by_pos: Vec<(u32, String)> = pages
        .iter()
        .map(|(_, p)| (p.position, p.url.clone()))
        .collect();
    by_pos.sort();
    assert_eq!(
        by_pos,
        vec![(0, "https://a.test".into()), (1, "https://b.test".into())]
    );
    assert!(
        pages
            .iter()
            .all(|(_, p)| p.opened_at == 1000 && p.closed_at == 0)
    );

    // empty batch = no-op
    assert!(
        !s.sync_targets(7, &[], 2000, true).unwrap(),
        "an empty batch moves nothing"
    );
}

#[test]
fn same_target_resync_is_a_refresh_not_a_second_row() {
    // Contract: (instance, target) identity wins first — a CDP
    // infoChanged (title/url moved) refreshes the row in place; the page
    // keeps its id, position, and opened_at (db.py: UPDATE only touches
    // url/title/closed_at).
    let (_d, mut s) = open_tmp();
    s.sync_targets(
        7,
        &[info("T1", "https://a.test", "old title", "")],
        1000,
        true,
    )
    .unwrap();
    let (k, _) = s.pages_of_instance(7, false).unwrap().remove(0);

    s.sync_targets(
        7,
        &[info("T1", "https://a.test/next", "new title", "")],
        2000,
        true,
    )
    .unwrap();
    let row = s.pages.get_row(&k).unwrap().expect("same row refreshed");
    assert_eq!(row.url, "https://a.test/next");
    assert_eq!(row.title, "new title");
    assert_eq!(row.opened_at, 1000); // untouched by the refresh
    assert_eq!(s.pages_of_instance(7, false).unwrap().len(), 1);
}

#[test]
fn reopen_with_new_target_revives_the_closed_row() {
    // Contract: a reopened window gets a fresh CDP target id; upsert must
    // find the most recent closed same-URL row and TAKE OVER that row
    // (rebind target_id, clear closed_at, refresh opened_at) instead of
    // inserting a duplicate — the Python E2E bug fixed before the rewrite.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T-old", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (k, _) = s.pages_of_instance(7, false).unwrap().remove(0);
    s.close_target(7, "T-old", 1500).unwrap();

    let (k2, mode) = s
        .upsert_target(
            7,
            &info("T-new", "https://a.test", "A again", ""),
            2000,
            true,
            None,
        )
        .unwrap();
    assert_eq!(mode, UpsertMode::Revive);
    assert_eq!(k2, k); // same page id across the reopen
    let row = s.pages.get_row(&k).unwrap().unwrap();
    assert_eq!(row.target_id, "T-new");
    assert_eq!(row.closed_at, 0);
    assert_eq!(row.opened_at, 2000);

    // a different URL does NOT revive — it inserts a new row
    let (_, mode) = s
        .upsert_target(7, &info("T-x", "https://z.test", "Z", ""), 3000, true, None)
        .unwrap();
    assert_eq!(mode, UpsertMode::Insert);
}

#[test]
fn a_known_page_navigating_in_place_stays_the_same_row() {
    // The pane names its row by id on every load. A same-target navigation must refresh that row
    // instead of falling through to target/url lookup and minting a second row.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let k = s.pages_of_instance(7, false).unwrap().remove(0).0;
    let (k2, mode) = s
        .upsert_target(
            7,
            &info("T1", "https://a.test/next", "Next", ""),
            2000,
            true,
            Some(k.id),
        )
        .unwrap();
    assert_eq!(mode, UpsertMode::Refresh);
    assert_eq!(k2, k);
    let row = s.pages.get_row(&k).unwrap().unwrap();
    assert_eq!(row.url, "https://a.test/next");
    assert_eq!(row.title, "Next");
    assert_eq!(row.opened_at, 1000, "navigation is not a reopen");
    assert_eq!(s.pages_of_instance(7, false).unwrap().len(), 1);
}

#[test]
fn a_live_row_rebound_to_a_new_target_keeps_its_first_open_time() {
    // Moving a page between windows changes its browser target while the row stays open; that is
    // not a reopen and must not overwrite the row's first-open timestamp.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T-old", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let k = s.pages_of_instance(7, false).unwrap().remove(0).0;
    let (k2, mode) = s
        .upsert_target(
            7,
            &info("T-new", "https://a.test", "A", ""),
            2000,
            true,
            Some(k.id),
        )
        .unwrap();
    assert_eq!(mode, UpsertMode::Refresh);
    assert_eq!(k2, k);
    let row = s.pages.get_row(&k).unwrap().unwrap();
    assert_eq!(row.target_id, "T-new");
    assert_eq!(row.opened_at, 1000);
    assert_eq!(s.pages_of_instance(7, false).unwrap().len(), 1);
}

#[test]
fn the_clicked_row_wins_over_a_same_url_duplicate() {
    // Contract: `/reopen` is a click on a ROW, not on a url. With a child and a
    // flat duplicate sharing one url (both closed at the same instant, so the
    // "latest closed" tie-break is a coin toss), the click must revive the row
    // the user named — same id, same parent, same position.
    let (_d, mut s) = open_tmp();
    s.sync_targets(
        7,
        &[
            info("T-parent", "https://p.test", "P", ""),
            info("T-child", "https://c.test", "C", "T-parent"),
        ],
        1000,
        true,
    )
    .unwrap();
    let rows = s.pages_of_instance(7, false).unwrap();
    let parent = rows
        .iter()
        .find(|(_, p)| p.target_id == "T-parent")
        .unwrap()
        .0
        .clone();
    let child = rows
        .iter()
        .find(|(_, p)| p.target_id == "T-child")
        .unwrap()
        .0
        .clone();
    // a flat duplicate of the child's url, opened later, top level
    s.sync_targets(
        7,
        &[info("T-dup", "https://c.test", "C dup", "")],
        1200,
        true,
    )
    .unwrap();
    let dup = s
        .pages_of_instance(7, false)
        .unwrap()
        .into_iter()
        .find(|(_, p)| p.target_id == "T-dup")
        .unwrap()
        .0
        .clone();
    // one bulk close: every row gets the same closed_at, so neither duplicate
    // can win a recency tie-break
    s.close_pages_of_instance(7, 2000).unwrap();
    assert_eq!(s.pages.get_row(&child).unwrap().unwrap().closed_at, 2000);
    assert_eq!(s.pages.get_row(&dup).unwrap().unwrap().closed_at, 2000);

    let (k, mode) = s
        .upsert_target(
            7,
            &info("T-reopen", "https://c.test", "C again", ""),
            3000,
            true,
            Some(child.id),
        )
        .unwrap();
    assert_eq!(mode, UpsertMode::Revive);
    assert_eq!(k, child, "the clicked row is the one that comes back");
    let back = s.pages.get_row(&child).unwrap().unwrap();
    assert_eq!(back.target_id, "T-reopen");
    assert_eq!(back.closed_at, 0);
    assert_eq!(back.parent_id, parent.id, "the click keeps the page tree");
    assert_eq!(back.position, 1, "and its place in the order");
    assert_ne!(
        s.pages.get_row(&dup).unwrap().unwrap().closed_at,
        0,
        "the duplicate stays closed"
    );
}

#[test]
fn a_clicked_row_follows_the_instance_that_now_serves_its_context() {
    // Contract: a click can revive a row whose instance has exited — the row
    // moves to whoever serves the context now, keeping id/parent/position, so
    // the panel still sees one page, not a closed row plus a newcomer.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let k = s.pages_of_instance(7, false).unwrap().remove(0).0;
    s.close_pages_of_instance(7, 1500).unwrap();
    let (k2, _) = s
        .upsert_target(
            9,
            &info("T9", "https://a.test", "A", ""),
            2000,
            true,
            Some(k.id),
        )
        .unwrap();
    assert_eq!(k2, k);
    let row = s.pages.get_row(&k).unwrap().unwrap();
    assert_eq!(row.instance_id, 9);
    assert_eq!(row.closed_at, 0);
    assert_eq!(
        s.pages_of_instance(9, false).unwrap().len(),
        1,
        "the new instance owns it"
    );
    assert_eq!(
        s.pages_of_instance(7, false).unwrap().len(),
        0,
        "the dead instance keeps no row"
    );
}

#[test]
fn reopen_cycles_never_duplicate_the_row() {
    // Contract: close -> reopen -> close -> reopen over one URL keeps a
    // single row (each sync finds the latest closed same-URL row and
    // revives it; no second row is ever inserted).
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (k1, _) = s.pages_of_instance(7, false).unwrap().remove(0);
    s.close_target(7, "T1", 1100).unwrap();

    // the second sync already revives k1 (latest closed, same URL)
    s.sync_targets(7, &[info("T2", "https://a.test", "A", "")], 2000, true)
        .unwrap();
    let k1_after = s.pages.get_row(&k1).unwrap().unwrap();
    assert_eq!(k1_after.target_id, "T2");
    assert_eq!(k1_after.closed_at, 0);

    s.close_target(7, "T2", 2500).unwrap();
    s.sync_targets(7, &[info("T3", "https://a.test", "A", "")], 3000, true)
        .unwrap();
    let rows = s.pages_of_instance(7, false).unwrap();
    assert_eq!(rows.len(), 1, "no duplicates across reopens");
    assert_eq!(rows[0].1.target_id, "T3");
}

// ================= parent backfill =================

#[test]
fn opener_id_backfills_once_and_never_overwrites() {
    // Contract: child's parent_id = the opener page (batch-local map
    // first, DB by target for an opener outside the batch); a first sight
    // sets it, a later sync must not move it (page_set_parent_once).
    let (_d, mut s) = open_tmp();
    let parent = info("T-p", "https://p.test", "P", "");
    let child = info("T-c", "https://c.test", "C", "T-p");
    s.sync_targets(7, &[parent, child], 1000, true).unwrap();

    let (ck, _) = s.page_by_target("T-c").unwrap().expect("child row");
    let (pk, _) = s.page_by_target("T-p").unwrap().expect("parent row");
    assert_eq!(s.pages.get_row(&ck).unwrap().unwrap().parent_id, pk.id);

    // a second sync with a DIFFERENT opener must not reparent
    s.sync_targets(
        7,
        &[info("T-c", "https://c.test/x", "C2", "other")],
        2000,
        true,
    )
    .unwrap();
    assert_eq!(s.pages.get_row(&ck).unwrap().unwrap().parent_id, pk.id);

    // opener outside this batch resolves through the DB (by_target)
    s.sync_targets(7, &[info("T-g", "https://g.test", "G", "T-c")], 3000, true)
        .unwrap();
    let (gk, _) = s.page_by_target("T-g").unwrap().unwrap();
    assert_eq!(s.pages.get_row(&gk).unwrap().unwrap().parent_id, ck.id);

    // page_children sorts the subtree
    assert_eq!(s.page_children(pk.id).unwrap().len(), 1);
}

// ================= close & teardown =================

#[test]
fn close_target_marks_closed_and_repeat_close_is_silent() {
    // Contract: the active path only closes the target; the row stays
    // (single teardown = targetDestroyed event -> close_target).
    // A second close of an already-closed target is a no-op (epoch None),
    // mirroring `WHERE closed_at IS NULL`.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    assert!(s.close_target(7, "T1", 1500).unwrap(), "a close moves");
    let row = s
        .pages_of_instance(7, false)
        .unwrap()
        .into_iter()
        .find(|(_, p)| p.target_id == "T1")
        .expect("closed row still in the live (non-deleted) list")
        .1;
    assert_eq!(row.closed_at, 1500);
    assert!(
        !s.close_target(7, "T1", 1600).unwrap(),
        "a second close writes nothing"
    );
    assert!(
        !s.close_target(7, "T-none", 1700).unwrap(),
        "an unknown target writes nothing"
    );
}

#[test]
fn mark_down_closes_everything_and_flags_the_instance() {
    // Contract: watcher end = running=0 + every open page of the instance
    // gets closed_at (the Python _mark_down pair); an already-down,
    // all-closed instance is a silent no-op.
    let (_d, mut s) = open_tmp();
    let ik = s
        .launch_started(None, "inbox", 9201, 4242, None, None)
        .unwrap();
    s.sync_targets(ik.id, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    s.sync_targets(ik.id, &[info("T2", "https://b.test", "B", "")], 2000, true)
        .unwrap();

    assert!(s.mark_down(ik.id, 3000).unwrap(), "teardown moves");
    let inst = s.instances.get_row(&ik).unwrap().unwrap();
    assert_eq!(inst.running, 0);
    let closed = s.pages_of_instance(ik.id, false).unwrap();
    assert!(closed.iter().all(|(_, p)| p.closed_at == 3000));

    assert!(!s.mark_down(ik.id, 4000).unwrap(), "idempotent silence");
}

// ================= soft delete rule =================

#[test]
fn delete_page_requires_closed_and_deletes_once() {
    // Contract: the "only closed pages can be deleted" invariant lives in
    // the store; deleting an open page errors, deleting twice errors, an
    // unknown page errors. deleted_at rows stay readable by history lists.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (k, _) = s.page_by_target("T1").unwrap().unwrap();

    assert!(s.delete_page(&k, 1500).is_err()); // still open
    s.close_target(7, "T1", 1600).unwrap();
    s.delete_page(&k, 1700).unwrap();
    assert_eq!(s.pages.get_row(&k).unwrap().unwrap().deleted_at, 1700);

    // live lists hide it, history lists keep it
    assert!(s.pages_of_instance(7, false).unwrap().is_empty());
    assert_eq!(s.pages_of_instance(7, true).unwrap().len(), 1);

    assert!(s.delete_page(&k, 1800).is_err()); // already deleted
    assert!(s.delete_page(&PageKey { id: 999 }, 1800).is_err()); // unknown
}

#[test]
fn a_pinned_page_cannot_be_deleted() {
    // Contract: the pin is the reader's "keep". A closed row that is pinned still
    // refuses the delete, and the refusal is a no-op (no epoch bump) — the panel
    // draws that refusal as a plain frame instead of the torn page, so the picture
    // and the store agree. Unpinning hands the row back to the list.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("P1", "https://p.test", "P", "")], 1000, true)
        .unwrap();
    let (k, _) = s.page_by_target("P1").unwrap().unwrap();
    s.close_target(7, "P1", 1100).unwrap();
    s.set_mark(k.id, PageMark::Pinned, 1200).unwrap();

    assert!(
        s.delete_page(&k, 1300).is_err(),
        "a pinned page must not be deletable"
    );
    assert_eq!(s.pages.get_row(&k).unwrap().unwrap().deleted_at, 0);

    s.set_pinned(k.id, false, 1400).unwrap();
    s.delete_page(&k, 1500).unwrap();
    assert_eq!(s.pages.get_row(&k).unwrap().unwrap().deleted_at, 1500);
}

#[test]
fn read_and_pin_are_orthogonal() {
    // Contract: the console row toggles read/unread, the page's status bar toggles pin. Neither
    // write clears the other; `PageMark::Pinned` remains a pin-only write that keeps `done`.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("R1", "https://r.test", "R", "")], 1000, true)
        .unwrap();
    let (k, _) = s.page_by_target("R1").unwrap().unwrap();

    s.set_mark(k.id, PageMark::Read, 1100).unwrap();
    let st = s.page_state(k.id).unwrap();
    assert!(st.read() && !st.is_pinned());
    let done = st.done;

    s.set_pinned(k.id, true, 1200).unwrap();
    let st = s.page_state(k.id).unwrap();
    assert!(st.is_pinned() && st.read() && st.done == done);

    s.set_mark(k.id, PageMark::Unread, 1300).unwrap();
    let st = s.page_state(k.id).unwrap();
    assert!(st.is_pinned() && !st.read() && st.done == 0);

    s.set_mark(k.id, PageMark::Pinned, 1400).unwrap();
    let st = s.page_state(k.id).unwrap();
    assert!(st.is_pinned() && st.done == 0);

    s.set_pinned(k.id, false, 1500).unwrap();
    let st = s.page_state(k.id).unwrap();
    assert!(!st.is_pinned() && !st.read());
}

// ================= instance lifecycle plumbing =================

#[test]
fn launch_started_reuses_rows_and_carries_config() {
    // Contract: profile-keyed instance row; a new launch reuses the old
    // row (proxy/extensions untouched, port/pid/running refreshed) —
    // instance_for_context finds exactly the latest row per profile.
    let (_d, mut s) = open_tmp();
    let k1 = s
        .launch_started(
            None,
            "work",
            9201,
            100,
            Some("http://127.0.0.1:7890"),
            Some("/ext"),
        )
        .unwrap();
    let (found, inst) = s
        .instance_for_context("work")
        .unwrap()
        .expect("profile indexed");
    assert_eq!(found, k1);
    assert_eq!(inst.proxy, "http://127.0.0.1:7890");
    assert_eq!(inst.extensions, "/ext");

    // reuse: same id, new port/pid, config survives
    let k2 = s
        .launch_started(Some(&k1), "work", 9202, 200, None, None)
        .unwrap();
    assert_eq!(k2, k1);
    let (_, inst) = s.instance_for_context("work").unwrap().unwrap();
    assert_eq!((inst.port, inst.pid, inst.running), (9202, 200, 1));
    assert_eq!(inst.proxy, "http://127.0.0.1:7890");

    assert!(s.instance_for_context("personal").unwrap().is_none());
}

#[test]
fn site_width_row_upsert_by_site() {
    // Contract: one row per site (remembered window width); a second put
    // for the same host overwrites through the func index roundtrip.
    let (_d, mut s) = open_tmp();
    let k = SiteWidthKey {
        id: s.next_id(state::SITE_WIDTH_ID).unwrap() as u32,
    };
    s.site_widths
        .put(
            &k,
            &SiteWidth {
                site: "a.test".into(),
                proportion: Quant::<4>::new(0.5),
            },
        )
        .unwrap();
    let (k2, mut w) = s.site_width("a.test").unwrap().unwrap();
    assert_eq!(k2, k);
    w.proportion = Quant::<4>::new(0.8);
    s.site_widths.put(&k2, &w).unwrap();
    let (_, w) = s.site_width("a.test").unwrap().unwrap();
    assert_eq!(w.proportion.0, 0.8);
    assert_eq!(
        s.site_widths_all().unwrap().len(),
        1,
        "overwrite, not append"
    );
}

// ================= tag toggle & paths =================

#[test]
fn page_tag_toggle_roundtrip_bumps_epoch() {
    // Contract: toggle adds then removes ("added"/"removed" semantics);
    // every toggle invalidates the panel (returns true/false = added).
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (pk, _) = s.page_by_target("T1").unwrap().unwrap();
    let tk = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &tk,
            &Tag {
                name: "unread".into(),
                parent_id: -1,
                ..Default::default()
            },
        )
        .unwrap();

    assert!(s.page_tag_toggle(&pk, &tk, 9000).unwrap()); // added
    assert_eq!(s.tags_of_page(&pk).unwrap(), vec![tk.clone()]);
    assert_eq!(s.pages_of_tag(&tk).unwrap(), vec![pk.clone()]);

    assert!(!s.page_tag_toggle(&pk, &tk, 9000).unwrap()); // removed
    assert!(s.tags_of_page(&pk).unwrap().is_empty());
}

#[test]
fn tag_path_walks_parents_to_the_root() {
    // Contract: the capsule path = root..name joined with "::"; a root
    // node returns its bare name; the walk stops at parent_id == -1.
    let (_d, mut s) = open_tmp();
    let root = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &root,
            &Tag {
                name: "state".into(),
                parent_id: -1,
                ..Default::default()
            },
        )
        .unwrap();
    let mid = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &mid,
            &Tag {
                name: "mood".into(),
                parent_id: root.id as i32,
                ..Default::default()
            },
        )
        .unwrap();
    let leaf = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &leaf,
            &Tag {
                name: "deep".into(),
                parent_id: mid.id as i32,
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(s.tag_path_string(&leaf).unwrap(), "state::mood::deep");
    assert_eq!(s.tag_path_string(&root).unwrap(), "state");
}

// ================= current_context state =================

#[test]
fn context_switch_validates_against_the_situation_tree() {
    // Contract: /ctx only accepts a leaf under the situation root; the
    // switch writes the state row and bumps the epoch (panel header must
    // re-render). Port of db.set_context's tree check + ctl_ctx broadcast.
    let (_d, mut s) = open_tmp();
    let sit = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &sit,
            &Tag {
                name: "situation".into(),
                parent_id: -1,
                required: 1,
                ..Default::default()
            },
        )
        .unwrap();
    let leaf = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &leaf,
            &Tag {
                name: "work".into(),
                parent_id: sit.id as i32,
                isolated: 1,
                ..Default::default()
            },
        )
        .unwrap();

    assert!(s.set_context("work").unwrap(), "a valid leaf writes");
    assert_eq!(s.state_text(state::CURRENT_CONTEXT).unwrap(), "work");

    assert!(!s.set_context("nope").unwrap()); // not a leaf: silent reject
    assert_eq!(s.state_text(state::CURRENT_CONTEXT).unwrap(), "work");
}

// ================= event-log orchestration (ADR-extension-protocol §4) =================

#[test]
fn observe_false_baseline_replay_emits_no_events() {
    // Contract: the reconnect baseline is NOT a page event — a daemon
    // restart must not flood the log with re-observations of pages that
    // did not change. The same sync with observe=true would emit two
    // page_open rows (Insert path).
    let (_d, mut s) = open_tmp();
    s.sync_targets(
        7,
        &[
            info("T1", "https://a.test", "A", ""),
            info("T2", "https://b.test", "B", ""),
        ],
        1000,
        false,
    )
    .unwrap();
    assert!(s.events_since(0, 10).unwrap().is_empty());
}

#[test]
fn page_lifecycle_transitions_emit_the_snapshot_kinds() {
    // Contract: insert + revive + refresh-navigation emit page_open; the
    // title-only refresh stays silent (metadata, not an event); close
    // paths (watcher + verb) emit page_close; the mark_down sweep emits
    // one close per still-open page (corpses get no destroyed events).
    let (_d, mut s) = open_tmp();
    let ik = InstanceKey {
        id: s.next_id(state::INSTANCE_ID).unwrap() as u32,
    };
    s.instances
        .put(
            &ik,
            &Instance {
                profile: "work".into(),
                port: 9301,
                pid: 1,
                running: 1,
                ..Default::default()
            },
        )
        .unwrap();

    s.sync_targets(ik.id, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap(); // Insert -> open
    s.sync_targets(ik.id, &[info("T1", "https://a.test", "A2", "")], 1100, true)
        .unwrap(); // title-only -> silent
    s.sync_targets(
        ik.id,
        &[info("T1", "https://a.test/x", "X", "")],
        1200,
        true,
    )
    .unwrap(); // navigation -> open
    s.close_target(ik.id, "T1", 1300).unwrap(); // watcher teardown -> close
    let ev: Vec<(String, u64)> = s
        .events_since(0, 10)
        .unwrap()
        .into_iter()
        .map(|(_, e)| (e.kind, e.at))
        .collect();
    assert_eq!(
        ev,
        vec![
            ("skiff:page_open".to_string(), 1000),
            ("skiff:page_open".to_string(), 1200),
            ("skiff:page_close".to_string(), 1300),
        ]
    );

    // mark_down sweep: reopen one page, kill the instance — one close.
    s.sync_targets(ik.id, &[info("T9", "https://z.test", "Z", "")], 2000, true)
        .unwrap();
    let before = s.events_since(0, 1000).unwrap().len();
    s.mark_down(ik.id, 2500).unwrap();
    let new = s.events_since(0, 1000).unwrap()[before..].to_vec();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].1.kind, "skiff:page_close");
}

#[test]
fn event_args_carry_the_self_describing_snapshot() {
    // Contract (args discipline): kind/page_id/ctx/url/title ride the
    // row — a consumer never calls back into mudra. ctx resolves through
    // the instance row. tag_set carries the FULL post-change id set.
    let (_d, mut s) = open_tmp();
    let ik = InstanceKey {
        id: s.next_id(state::INSTANCE_ID).unwrap() as u32,
    };
    s.instances
        .put(
            &ik,
            &Instance {
                profile: "work".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.sync_targets(ik.id, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (_, e) = &s.events_since(0, 1).unwrap()[0];
    let args: serde_json::Value = serde_json::from_str(&e.args).unwrap();
    assert_eq!(args["kind"], "skiff:page_open");
    assert_eq!(args["ctx"], "work");
    assert_eq!(args["url"], "https://a.test");
    assert_eq!(args["title"], "A");

    let pk = s.page_by_target("T1").unwrap().unwrap().0;
    let t1 = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    let t2 = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &t1,
            &Tag {
                name: "read".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.tags
        .put(
            &t2,
            &Tag {
                name: "star".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.page_tag_toggle(&pk, &t1, 1500).unwrap();
    s.page_tag_replace(&pk, &[t1.id, t2.id], 1600).unwrap();
    let tags: Vec<serde_json::Value> = s
        .events_since(0, 100)
        .unwrap()
        .into_iter()
        .filter(|(_, e)| e.kind == "skiff:tag_set")
        .map(|(_, e)| serde_json::from_str(&e.args).unwrap())
        .collect();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0]["tag_ids"], serde_json::json!([t1.id]));
    assert_eq!(tags[1]["tag_ids"], serde_json::json!([t1.id, t2.id]));
    assert_eq!(tags[1]["page_id"], serde_json::json!(pk.id));
}

#[test]
fn refresh_targets_carries_a_title_that_no_event_announces() {
    // Chromium does not emit `Target.targetInfoChanged` for a document title
    // change, so a live row only learns its title from this reconcile. It must
    // write on a difference, stay quiet otherwise (the epoch is watched by the
    // panel), and never leave a new target invisible.
    let (_d, mut s) = open_tmp();
    let born = info("T1", "https://x.test/", "", "");
    s.sync_targets(1, std::slice::from_ref(&born), 100, false)
        .unwrap();
    assert_eq!(s.page_by_target("T1").unwrap().unwrap().1.title, "");

    let loaded = info("T1", "https://x.test/", "Real Title", "");
    assert!(
        s.refresh_targets(1, std::slice::from_ref(&loaded), 200)
            .unwrap(),
        "a title change is a change"
    );
    assert_eq!(
        s.page_by_target("T1").unwrap().unwrap().1.title,
        "Real Title"
    );

    assert!(
        !s.refresh_targets(1, std::slice::from_ref(&loaded), 300)
            .unwrap(),
        "same snapshot, no write"
    );

    // a target nobody announced (missed targetCreated) still gets a row
    let missed = info("T2", "https://y.test/", "Other", "");
    assert!(s.refresh_targets(1, &[loaded, missed], 400).unwrap());
    assert!(s.page_by_target("T2").unwrap().is_some());
}

#[test]
fn close_pages_of_instance_retires_the_rows_a_dead_browser_left_open() {
    // A stopped instance has no open pages. The panel draws open rows live, so
    // leaving them was the reason a dead page kept looking alive.
    let (_d, mut s) = open_tmp();
    s.sync_targets(1, &[info("T1", "https://x.test/", "X", "")], 100, false)
        .unwrap();
    s.sync_targets(2, &[info("T9", "https://z.test/", "Z", "")], 100, false)
        .unwrap();

    assert!(s.close_pages_of_instance(1, 500).unwrap());
    // `page_by_target` is the OPEN-row lookup, so the retired row comes from the
    // all-rows read
    let row = s
        .pages_of_instance(1, false)
        .unwrap()
        .into_iter()
        .find(|(_, p)| p.target_id == "T1")
        .expect("row survives its close")
        .1;
    assert_ne!(row.closed_at, 0);
    assert!(
        !s.close_pages_of_instance(1, 600).unwrap(),
        "nothing left open"
    );
    // another instance keeps its own open page
    assert_eq!(s.page_by_target("T9").unwrap().unwrap().1.closed_at, 0);
}

#[test]
fn a_page_closed_without_a_read_mark_stays_unread() {
    let (_d, mut s) = open_tmp();
    let batch = vec![info("T1", "https://a.test", "A", "")];
    s.sync_targets(7, &batch, 1000, true).unwrap();
    let pk = s.pages_of_instance(7, false).unwrap().remove(0).0;
    s.take_touched();

    s.close_page_unread(&pk, 3000).unwrap();
    assert!(s.take_touched().pages.contains(&pk.id), "unread close touches");
    let row = s.pages.get_row(&pk).unwrap().unwrap();
    assert_eq!(row.closed_at, 3000);
    let state = s.page_state(pk.id).unwrap();
    assert_eq!(state.done, 0, "z closes the tab, it does not finish the page");
    assert!(!state.read(), "the read mark is the reader's to set");
}

#[test]
fn a_page_closed_as_unread_clears_an_existing_read_mark() {
    let (_d, mut s) = open_tmp();
    let batch = vec![info("T1", "https://a.test", "A", "")];
    s.sync_targets(7, &batch, 1000, true).unwrap();
    let pk = s.pages_of_instance(7, false).unwrap().remove(0).0;
    s.mark_done(pk.id, 2000).unwrap();
    assert!(s.page_state(pk.id).unwrap().read());

    s.close_page_as_unread(&pk, 3000).unwrap();
    let row = s.pages.get_row(&pk).unwrap().unwrap();
    assert_eq!(row.closed_at, 3000);
    let state = s.page_state(pk.id).unwrap();
    assert_eq!(state.done, 0, "capital Z clears the read mark");
    assert!(!state.read());
}

// ================= the touched journal (the delta push's input) =================

#[test]
fn every_page_and_tag_write_records_the_ids_it_touched() {
    // Contract (ADR-console-delta-push): the store reports which rows moved and
    // the daemon shapes the delta from that alone. A write path that forgets to
    // touch is a panel that stays stale with nothing to show for it, so each
    // path is asserted rather than trusted.
    let (_d, mut s) = open_tmp();

    let batch = vec![info("T1", "https://a.test", "A", "")];
    s.sync_targets(7, &batch, 1000, true).unwrap();
    let touched = s.take_touched();
    assert_eq!(touched.pages.len(), 1, "an insert touches its page");

    let pages = s.pages_of_instance(7, false).unwrap();
    let pk = pages[0].0.clone();
    assert!(s.take_touched().is_empty(), "reads touch nothing");

    let (root, _) = s.create_tag(-1, "probe-root").unwrap();
    assert_eq!(
        s.take_touched().tags.iter().copied().collect::<Vec<_>>(),
        vec![root.id],
        "a created tag is a tag touch"
    );
    let (child, _) = s.create_tag(root.id as i32, "child").unwrap();
    assert_eq!(
        s.take_touched().tags.iter().copied().collect::<Vec<_>>(),
        vec![child.id]
    );

    s.page_tag_replace(&pk, &[child.id], 2000).unwrap();
    assert_eq!(
        s.take_touched().pages.iter().copied().collect::<Vec<_>>(),
        vec![pk.id],
        "a tag edge is part of the page's row"
    );

    s.close_page(&pk, 3000).unwrap();
    assert!(s.take_touched().pages.contains(&pk.id), "close touches");
    assert!(
        s.page_state(pk.id).unwrap().done != 0,
        "an explicit close marks the page read"
    );
    s.delete_page(&pk, 4000).unwrap();
    assert!(s.take_touched().pages.contains(&pk.id), "delete touches");

    // a no-op write touches nothing, so the daemon says nothing
    assert!(s.close_page(&pk, 5000).unwrap().is_none());
    assert!(s.take_touched().is_empty());
}

// ================= URL identity (the by_url face) =================

#[test]
fn url_identity_ignores_fragments_and_prefers_live_then_newest_closed() {
    // Contract: a page's url is identified by its base url — a fragment is a position inside the
    // same document. page_by_url answers the row in the context (same ctx only): a live row first,
    // else the newest closed id; the open door resolves a link through it before minting a row,
    // and the save door dedupes the same way.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test/doc#one", "A", "")], 1000, true)
        .unwrap();
    let (k1, _) = s.page_by_target("T1").unwrap().unwrap();

    fn by_url(s: &SkiffStore, q: &str) -> Option<u64> {
        s.page_by_url(7, q).unwrap().map(|k| k.id)
    }
    assert_eq!(by_url(&s, "https://a.test/doc#two"), Some(k1.id));
    assert_eq!(by_url(&s, "https://a.test/doc"), Some(k1.id));
    assert_eq!(by_url(&s, "https://a.test/doc2"), None);
    // Another context (instance) does not see this row: URL identity is per ctx.
    assert_eq!(s.page_by_url(8, "https://a.test/doc").unwrap(), None);

    // the save door dedupes on the base url, fragment variant included
    assert_eq!(
        s.collect_page(7, "https://a.test/doc#three", 1500).unwrap(),
        k1.id
    );
    assert_eq!(s.pages_of_instance(7, false).unwrap().len(), 1);

    // closed rows answer by newest id; a reopen revives the closed row and makes it live again
    s.close_target(7, "T1", 1600).unwrap();
    s.sync_targets(7, &[info("T2", "https://b.test/x", "B", "")], 2000, true)
        .unwrap();
    let (k2, _) = s.page_by_target("T2").unwrap().unwrap();
    s.close_target(7, "T2", 2100).unwrap();
    assert_eq!(by_url(&s, "https://a.test/doc#x"), Some(k1.id));
    assert_eq!(by_url(&s, "https://b.test/x#f"), Some(k2.id));

    s.sync_targets(7, &[info("T3", "https://b.test/x", "B", "")], 3000, true)
        .unwrap();
    let live = by_url(&s, "https://b.test/x").unwrap();
    assert_eq!(live, k2.id, "reopen revives the closed row instead of adding one");
    assert_eq!(
        s.pages.get_row(&k2).unwrap().unwrap().closed_at,
        0
    );
}

#[test]
fn url_identity_never_answers_deleted_rows_and_documents_answer_their_root() {
    // Contract: soft-deleted rows never answer (re-ingesting a deleted url is a new intent). A
    // document's identity row is its root: a view row is a pane, not the identity, and the save
    // door reuses the root for a fragment variant of the document url.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test/gone", "G", "")], 1000, true)
        .unwrap();
    let (k, _) = s.page_by_target("T1").unwrap().unwrap();
    s.close_target(7, "T1", 1100).unwrap();
    s.delete_page(&k, 1200).unwrap();
    assert_eq!(s.page_by_url(7, "https://a.test/gone").unwrap(), None);
    assert_eq!(s.page_by_url(7, "https://a.test/gone#f").unwrap(), None);

    // A document view row (browser target) is not the identity row.
    s.sync_targets(
        7,
        &[info("D1", "https://a.test/book.pdf", "Book", "")],
        2000,
        true,
    )
    .unwrap();
    assert_eq!(s.page_by_url(7, "https://a.test/book.pdf").unwrap(), None);
    assert_eq!(s.page_by_url(7, "https://a.test/book.pdf#page=2").unwrap(), None);

    // The root is: the open door finds it, and the save door reuses it for any fragment variant.
    let root = s
        .insert_doc_root(7, "https://a.test/book.pdf", "Book", 2500)
        .unwrap();
    assert_eq!(
        s.page_by_url(7, "https://a.test/book.pdf#page=2")
            .unwrap()
            .map(|k| k.id),
        Some(root.id)
    );
    assert_eq!(
        s.collect_page(7, "https://a.test/book.pdf#page=4", 2600)
            .unwrap(),
        root.id
    );
    assert_eq!(s.pages_of_instance(7, false).unwrap().len(), 2);
}

#[test]
fn compact_keeps_the_rows_it_flushes() {
    // Contract: compaction reclaims dead bytes and leaves the visible rows intact.
    let (_d, mut s) = open_tmp();
    s.sync_targets(7, &[info("T1", "https://a.test", "A", "")], 1000, true)
        .unwrap();
    let (k, _) = s.page_by_target("T1").unwrap().unwrap();
    s.close_target(7, "T1", 1100).unwrap();
    s.compact().unwrap();
    assert_eq!(
        s.page_by_url(7, "https://a.test").unwrap().map(|k| k.id),
        Some(k.id)
    );
    assert_eq!(s.pages.get_row(&k).unwrap().unwrap().deleted_at, 0);
}

#[test]
fn dedupe_urls_merges_duplicates_into_the_identity_row() {
    // Contract: one url is one row per ctx. A store written before that rule can hold duplicate
    // groups; dedupe_urls keeps the identity row page_by_url answers, folds the others' marks in
    // (pin, read, comment, rank, tags, opens), moves their children, and soft-deletes them.
    let (_d, mut s) = open_tmp();
    let t1 = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    let t2 = TagKey {
        id: s.next_id(state::TAG_ID).unwrap() as u32,
    };
    s.tags
        .put(
            &t1,
            &Tag {
                name: "one".into(),
                ..Default::default()
            },
        )
        .unwrap();
    s.tags
        .put(
            &t2,
            &Tag {
                name: "two".into(),
                ..Default::default()
            },
        )
        .unwrap();

    // Two live rows for one url (the old tab-navigation path could mint the pair).
    s.sync_targets(
        7,
        &[
            info("T1", "https://dup.test/a", "A", ""),
            info("T2", "https://dup.test/a", "A", ""),
        ],
        1000,
        true,
    )
    .unwrap();
    let mut rows = s.pages_of_instance(7, false).unwrap();
    rows.sort_by_key(|(k, _)| k.id);
    let (keep, _) = rows[0].clone();
    let (loser, _) = rows[1].clone();

    s.page_tag_toggle(&keep, &t1, 1050).unwrap();
    s.set_page_rank(keep.id, RankAxis::Importance, 3).unwrap();
    s.note_open(keep.id, 1100).unwrap();
    s.note_open(loser.id, 1400).unwrap();
    s.mark_done(loser.id, 1300).unwrap();
    s.set_pinned(loser.id, true, 1450).unwrap();
    s.set_page_comment(loser.id, "from the loser").unwrap();
    s.page_tag_toggle(&loser, &t2, 1250).unwrap();
    // A frozen (pinned) row takes no further opens; the merged log is still the union.
    s.note_open(loser.id, 1500).unwrap();
    // A child of the loser moves under the kept row.
    let kid = s
        .upsert_target(
            7,
            &info("T3", "https://dup.test/child", "Child", "T2"),
            1600,
            true,
            None,
        )
        .unwrap()
        .0
        .id;
    s.set_parent(kid, loser.id).unwrap();

    let merged = s.dedupe_urls(2000).unwrap();
    assert_eq!(merged.len(), 1, "{merged:?}");
    assert_eq!(merged[0].0, keep.id);
    assert_eq!(merged[0].1, vec![loser.id]);

    let kept_row = s.pages.get_row(&keep).unwrap().unwrap();
    assert_eq!(kept_row.deleted_at, 0);
    assert_eq!(kept_row.closed_at, 0, "the live row is the identity row here");
    let gone = s.pages.get_row(&loser).unwrap().unwrap();
    assert_ne!(gone.deleted_at, 0);
    assert_ne!(gone.closed_at, 0);

    let state = s.page_state(keep.id).unwrap();
    assert!(state.is_pinned(), "pin folded in");
    assert!(state.read(), "read folded in");
    assert_eq!(state.done, 1300);
    assert_eq!(state.comment, "from the loser");
    assert_eq!(state.importance, 3);
    assert!(state.opens.iter().any(|t| t == 1100));
    assert!(state.opens.iter().any(|t| t == 1400));

    let tags: Vec<u32> = s
        .tags_of_page(&keep)
        .unwrap()
        .into_iter()
        .map(|k| k.id)
        .collect();
    assert!(tags.contains(&t1.id) && tags.contains(&t2.id), "{tags:?}");
    assert!(s.tags_of_page(&loser).unwrap().is_empty());
    assert_eq!(s.pages.get_row(&PageKey { id: kid }).unwrap().unwrap().parent_id, keep.id);
    assert_eq!(
        s.page_by_url(7, "https://dup.test/a").unwrap().map(|k| k.id),
        Some(keep.id)
    );
    assert!(s.dedupe_urls(2100).unwrap().is_empty(), "a second pass is a no-op");

    // Closed dups keep the newest closed row; document roots fold to one root and keep views.
    s.sync_targets(
        7,
        &[
            info("C1", "https://dup.test/b", "B", ""),
            info("C2", "https://dup.test/b", "B", ""),
        ],
        3000,
        true,
    )
    .unwrap();
    let mut closed = s
        .pages_of_instance(7, false)
        .unwrap()
        .into_iter()
        .filter(|(_, p)| p.url == "https://dup.test/b")
        .collect::<Vec<_>>();
    closed.sort_by_key(|(k, _)| k.id);
    s.close_target(7, "C1", 3100).unwrap();
    s.close_target(7, "C2", 3200).unwrap();
    let merged = s.dedupe_urls(3300).unwrap();
    assert_eq!(merged.len(), 1, "{merged:?}");
    assert_eq!(merged[0].0, closed[1].0.id, "newest closed wins");
    assert_eq!(merged[0].1, vec![closed[0].0.id]);
    assert_eq!(
        s.page_by_url(7, "https://dup.test/b").unwrap().map(|k| k.id),
        Some(closed[1].0.id)
    );

    let r1 = s.insert_doc_root(7, "https://dup.test/book.pdf", "Book", 4000).unwrap();
    let r2 = s.insert_doc_root(7, "https://dup.test/book.pdf", "Book", 4100).unwrap();
    let view = s
        .insert_doc_child(7, r1.id, "https://dup.test/book.pdf#skiff=pdf:2:0", "Chapter", 4200)
        .unwrap();
    let merged = s.dedupe_urls(4300).unwrap();
    assert_eq!(merged.len(), 1, "{merged:?}");
    assert_eq!(merged[0].0, r1.id, "live root, smallest id, is kept");
    assert_eq!(merged[0].1, vec![r2.id]);
    assert_eq!(
        s.pages.get_row(&view).unwrap().unwrap().parent_id,
        r1.id,
        "the child hangs under the kept root"
    );
    assert_eq!(
        s.page_by_url(7, "https://dup.test/book.pdf").unwrap().map(|k| k.id),
        Some(r1.id)
    );
}
