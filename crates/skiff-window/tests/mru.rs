//! The recency order behind `p` (live pages) and `x`/`c` (tab stepping).
//!
//! `mru_order` is the pure half: given one tab's page id per slot and the process-wide recency
//! list, which slot comes first. Nothing here needs a window.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use skiff_window::app::mru_order;

#[test]
fn recently_viewed_pages_come_first_in_their_viewing_order() {
    // Tabs: console (0), page 11, page 12, page 13. Viewer last looked at 13, before that 11.
    let ids = [0, 11, 12, 13];
    let recent = [13, 11];
    // 13, 11, then the never-viewed page 12 (strip order), then the console at the end.
    assert_eq!(mru_order(&ids, &recent), vec![3, 1, 2, 0]);
}

#[test]
fn unviewed_pages_and_zeros_fall_back_to_strip_order() {
    let ids = [0, 5, 0, 6];
    assert_eq!(mru_order(&ids, &[]), vec![1, 3, 0, 2]);
    // A stale recency entry for a closed page does not disturb the rest.
    assert_eq!(mru_order(&ids, &[99, 6]), vec![3, 1, 0, 2]);
}

#[test]
fn a_walk_over_the_order_visits_every_tab_once_and_wraps() {
    let ids = [10, 11, 12];
    let recent = [12, 10];
    let order = mru_order(&ids, &recent);
    assert_eq!(order, vec![2, 0, 1]);
    // Stepping from the active slot (the head) with +1 visits the rest and returns home.
    let mut at = 0usize;
    let mut seen = vec![order[at]];
    for _ in 0..3 {
        at = (at + 1) % order.len();
        seen.push(order[at]);
    }
    assert_eq!(seen, vec![2, 0, 1, 2]);
}
