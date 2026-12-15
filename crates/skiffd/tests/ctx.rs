//! The context the daemon reports is the one the store was told to switch to.
//!
//! `set_context` writes `state::CURRENT_CONTEXT`; `/forest`'s `current`, `/status` and the ctx a
//! saved link lands in all read it back through `ctx_name`. The two used to be different slots, so
//! every switch was invisible and the daemon answered the initial state for ever.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use skiff_store::{SkiffStore, Tag, TagKey, state};

use skiffd::verbs::ctx_name;

/// A `situation` root with one leaf under it — the shape `set_context` insists on.
fn situation_leaf(store: &mut SkiffStore, leaf: &str) {
    let root = TagKey { id: 1 };
    store
        .tags
        .put(
            &root,
            &Tag {
                parent_id: -1,
                name: "situation".into(),
                ..Tag::default()
            },
        )
        .expect("root tag");
    store
        .tags
        .put(
            &TagKey { id: 2 },
            &Tag {
                parent_id: 1,
                name: leaf.into(),
                ..Tag::default()
            },
        )
        .expect("leaf tag");
}

#[test]
fn the_reported_context_is_the_slot_set_context_writes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = SkiffStore::open(dir.path()).expect("store");

    // nothing written yet: the initial state has a name
    assert_eq!(ctx_name(&store).expect("ctx"), "inbox");

    situation_leaf(&mut store, "work");
    assert!(store.set_context("work").expect("switch"), "leaf was accepted");

    assert_eq!(
        store.state_text(state::CURRENT_CONTEXT).expect("slot"),
        "work",
        "the writer's slot"
    );
    assert_eq!(
        ctx_name(&store).expect("ctx"),
        "work",
        "the daemon must read the slot the writer writes"
    );
}
