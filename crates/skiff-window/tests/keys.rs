//! The key table, tested where no window is needed.
//!
//! `shortcut` is the whole of "which key does what" (ADR-0006); `take` is the same table with the two
//! claims a page can have on the keyboard. Keeping both pure means a key can be moved and checked
//! without a display, which is the difference between "I bound it" and "it is bound".
use skiff_window::app::{shortcut, session, take, Action};

#[test]
fn q_is_the_index_page_and_alt_q_is_its_menu() {
    assert_eq!(shortcut(b'q', false), Some(Action::Console));
    assert_eq!(shortcut(b'q', true), Some(Action::ConsoleMenu));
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

#[test]
fn nothing_is_taken_while_a_text_field_is_focused() {
    // The bug this settles: `d` in a search box scrolled the page instead of typing.
    for key in [b's', b'S', b'o', b'O', b'z', b'e', b'd', b'q', b'k', b'j'] {
        assert_eq!(take(key, false, false, true), None, "bare {}", key as char);
        assert_eq!(take(key, true, false, true), None, "alt+{}", key as char);
    }
}

#[test]
fn a_hint_or_omnibar_session_keeps_every_key() {
    // Its labels are the page's to read, so the whole table waits, Alt included.
    for key in [b's', b'o', b'z', b'd', b'q'] {
        assert_eq!(take(key, false, true, false), None, "bare {}", key as char);
        assert_eq!(take(key, true, true, false), None, "alt+{}", key as char);
    }
}

#[test]
fn the_table_is_untouched_when_the_page_claims_nothing() {
    assert_eq!(take(b'd', false, false, false), Some(Action::Scroll(120)));
    assert_eq!(take(b's', false, false, false), Some(Action::Session(session::HINT)));
    assert_eq!(take(b'z', false, false, false), Some(Action::Close));
    assert_eq!(take(b'q', false, false, false), Some(Action::Console));
    assert_eq!(take(b'q', true, false, false), Some(Action::ConsoleMenu));
}
