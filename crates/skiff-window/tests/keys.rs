//! The key table, tested where no window is needed.
//!
//! `shortcut` is the whole of "which key does what" (ADR-0006); the handler around it only turns the
//! answer into a call. Keeping the table pure means a key can be moved and checked without a display,
//! which is the difference between "I bound it" and "it is bound".
use skiff_window::app::{shortcut, session, Action};

#[test]
fn alt_q_opens_the_index_page() {
    assert_eq!(shortcut(b'q', true), Some(Action::Console));
}

#[test]
fn bare_q_belongs_to_the_page() {
    assert_eq!(shortcut(b'q', false), None);
}

#[test]
fn alt_c_was_retired_for_alt_q() {
    // The console tab had two names for a while; a second key for one action is clutter, not a fallback.
    assert_eq!(shortcut(b'c', true), None);
}

#[test]
fn s_and_o_pick_a_destination_by_modifier() {
    assert_eq!(shortcut(b's', false), Some(Action::Session(session::HINT)));
    assert_eq!(shortcut(b'S', false), Some(Action::Session(session::HINT_TAB)));
    assert_eq!(shortcut(b's', true), Some(Action::Session(session::HINT_WINDOW)));
    assert_eq!(shortcut(b'o', false), Some(Action::Session(session::OMNIBAR)));
    assert_eq!(shortcut(b'O', false), Some(Action::Session(session::OMNIBAR_TAB)));
    assert_eq!(shortcut(b'o', true), Some(Action::Session(session::OMNIBAR_WINDOW)));
}

#[test]
fn alt_k_and_alt_j_step_the_strip() {
    assert_eq!(shortcut(b'k', true), Some(Action::StepTab(1)));
    assert_eq!(shortcut(b'j', true), Some(Action::StepTab(-1)));
    assert_eq!(shortcut(b'k', false), None);
}

#[test]
fn z_closes_and_letters_scroll() {
    assert_eq!(shortcut(b'z', false), Some(Action::Close));
    assert_eq!(shortcut(b'e', false), Some(Action::Scroll(-120)));
    assert_eq!(shortcut(b'd', false), Some(Action::Scroll(120)));
}

#[test]
fn t_stays_unbound_until_the_geometry_works() {
    // ADR-0009: a key that opens a page nobody can see is worse than a key that does nothing.
    assert_eq!(shortcut(b't', false), None);
    assert_eq!(shortcut(b't', true), None);
}
