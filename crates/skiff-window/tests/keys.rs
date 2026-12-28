//! The key table, tested where no window is needed.
//!
//! `shortcut` is the whole of "which key does what" (ADR-0006 plus mudra's table, ported row by row);
//! `take` is the same table with the two claims a page can have on the keyboard. Keeping both pure means
//! a key can be moved and checked without a display, which is the difference between "I bound it" and
//! "it is bound". `closes_window` is here for the same reason: `z`'s rule is one number, and that number
//! is what was wrong.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use skiff_window::app::{
    Action, CloseFamily, Move, Yank, action_for_name, close_target_index, closable, closes_window,
    next_tab_index, session, shortcut, take, yank,
};

#[test]
fn default_keymap_agrees_with_the_shortcut_table() {
    for b in skiff_keys::DEFAULTS {
        let Some(action) = action_for_name(b.action) else {
            panic!("no Action for {}", b.action);
        };
        for spec in b.keys {
            let Some((key, alt)) = skiff_keys::parse_key(spec) else {
                panic!("bad key {spec}");
            };
            assert_eq!(shortcut(key, alt), Some(action), "{} {spec}", b.action);
        }
    }
}

#[test]
fn colon_opens_the_command_line() {
    assert_eq!(
        shortcut(b':', false),
        Some(Action::Session(session::COMMAND))
    );
    assert_eq!(shortcut(b':', true), None);
}

#[test]
fn a_is_the_index_page_and_alt_a_is_its_menu() {
    // `q`/`a` swapped 2026-12-16: the index moved to `a`, the omnibar took `q` as `o`'s second name.
    assert_eq!(shortcut(b'a', false), Some(Action::Console));
    assert_eq!(shortcut(b'a', true), Some(Action::ConsoleMenu));
    assert_eq!(
        shortcut(b'q', false),
        Some(Action::Session(session::OMNIBAR))
    );
    assert_eq!(
        shortcut(b'Q', false),
        Some(Action::Session(session::OMNIBAR_TAB))
    );
    assert_eq!(shortcut(b'q', true), None);
}

#[test]
fn alt_c_was_retired_for_alt_q() {
    // The console tab had two names for a while; a second key for one action is clutter, not a fallback.
    assert_eq!(shortcut(b'c', true), None);
}

#[test]
fn s_and_o_pick_a_destination_by_modifier() {
    assert_eq!(shortcut(b's', false), Some(Action::Session(session::HINT)));
    assert_eq!(
        shortcut(b'S', false),
        Some(Action::Session(session::HINT_TAB))
    );
    assert_eq!(
        shortcut(b's', true),
        Some(Action::Session(session::HINT_TAB_BG))
    );
    // `Alt+Shift+s` (the old background chord) is retired; `Alt+s` is the background tab now.
    assert_eq!(shortcut(b'S', true), None);
    // `t` is the reader's table of contents now (the sidecar entry is `<digit>s`).
    assert_eq!(shortcut(b't', false), Some(Action::Reader("toc")));
    assert_eq!(shortcut(b't', true), None);
    // Reader keys: chapter walk and zoom.
    assert_eq!(shortcut(b'[', false), Some(Action::Reader("prev")));
    assert_eq!(shortcut(b']', false), Some(Action::Reader("next")));
    assert_eq!(shortcut(b'=', false), Some(Action::Reader("zoomin")));
    assert_eq!(shortcut(b'-', false), Some(Action::Reader("zoomout")));
    assert_eq!(shortcut(b'_', false), Some(Action::Reader("zoomreset")));
    // Alt+Shift+o / Alt+Shift+w were the swarm destinations; swarm is gone, so they are free.
    assert_eq!(shortcut(b'O', true), None);
    assert_eq!(shortcut(b'W', true), None);
    assert_eq!(
        shortcut(b'o', false),
        Some(Action::Session(session::OMNIBAR))
    );
    assert_eq!(
        shortcut(b'O', false),
        Some(Action::Session(session::OMNIBAR_TAB))
    );
    assert_eq!(
        shortcut(b'o', true),
        Some(Action::Session(session::OMNIBAR_WINDOW))
    );
    // Alt+digit moves the current page to a window instance: 0 = main, 1..9 = sidecar N.
    for n in 0..=9u32 {
        assert_eq!(shortcut(b'0' + n as u8, true), Some(Action::MoveTo(n)));
        assert_eq!(shortcut(b'0' + n as u8, false), None);
    }
}

#[test]
fn shift_a_is_no_longer_the_omnibar() {
    // The `a` family moved to the index; the omnibar's second pair is `q`/`Q` now.
    assert_eq!(shortcut(b'A', false), None);
}

#[test]
fn alt_j_and_alt_k_step_the_strip() {
    // j is down/next, k is up/previous; `x`/`c` is the plain left-hand page walk.
    assert_eq!(shortcut(b'j', true), Some(Action::StepTab(1)));
    assert_eq!(shortcut(b'k', true), Some(Action::StepTab(-1)));
    // Alt+w/Alt+r are not a second walk: lowercase w/r are history back/forward.
    assert_eq!(shortcut(b'w', true), None);
    assert_eq!(shortcut(b'r', true), None);
    // Bare `k` is mudra's line up, not a tab: the shift of meaning is the Alt, exactly as it is for `s`.
    assert_eq!(shortcut(b'k', false), Some(Action::Scroll(Move::Line(-1))));
}

#[test]
fn x_and_c_walk_the_strip_mudras_way() {
    // mudra's prevPage/nextPage walked its list of open pages; in skiff that list is the strip, so the
    // two keys are the walk ADR-0006 already had, reached from the keys a mudra hand knows.
    assert_eq!(shortcut(b'c', false), Some(Action::StepTab(1)));
    assert_eq!(shortcut(b'x', false), Some(Action::StepTab(-1)));
}

#[test]
fn e_and_d_move_half_a_page_and_their_shift_forms_a_whole_one() {
    // The layout's whole idea: the plain key is the move you repeat, its shift form the one you take
    // when you are skipping ahead. `SPC` is page-down's second key, where a thumb already rests.
    assert_eq!(shortcut(b'e', false), Some(Action::Scroll(Move::Half(-1))));
    assert_eq!(shortcut(b'E', false), Some(Action::Scroll(Move::Page(-1))));
    assert_eq!(shortcut(b'd', false), Some(Action::Scroll(Move::Half(1))));
    assert_eq!(shortcut(b'D', false), Some(Action::Scroll(Move::Page(1))));
    assert_eq!(shortcut(b' ', false), Some(Action::Scroll(Move::Page(1))));
}

#[test]
fn h_j_k_l_move_one_line_at_a_time() {
    assert_eq!(shortcut(b'k', false), Some(Action::Scroll(Move::Line(-1))));
    assert_eq!(shortcut(b'j', false), Some(Action::Scroll(Move::Line(1))));
    assert_eq!(
        shortcut(b'h', false),
        Some(Action::Scroll(Move::Column(-1)))
    );
    assert_eq!(shortcut(b'l', false), Some(Action::Scroll(Move::Column(1))));
}

#[test]
fn g_and_shift_g_go_to_the_top_and_the_bottom() {
    // The two the reader noticed were missing. mudra had them as `scrollTop`/`scrollBottom` on exactly
    // these keys (with an `N%` prefix on `g`, which needs a count that outlives one keypress).
    assert_eq!(shortcut(b'g', false), Some(Action::Scroll(Move::Top)));
    assert_eq!(shortcut(b'G', false), Some(Action::Scroll(Move::Bottom)));
    // Neither is reachable with Alt: the Alt column of this table belongs to the strip and the windows.
    assert_eq!(shortcut(b'g', true), None);
    assert_eq!(shortcut(b'G', true), None);
}

#[test]
fn home_and_end_stay_the_pages_own_keys() {
    // mudra bound neither, and skiff must not either: a key with no text arrives as `character` 0, so an
    // entry there would take every arrow, `Home`, `End` and `Esc` on the way past. What those keys do is
    // the browser's own scrolling, which is the right behaviour for both.
    for key in [0u8, b'\t', 0x1b, 0x7f] {
        assert_eq!(shortcut(key, false), None, "key {key}");
        assert_eq!(shortcut(key, true), None, "alt+key {key}");
    }
}

#[test]
fn w_and_r_walk_the_pages_history() {
    assert_eq!(shortcut(b'w', false), Some(Action::History(-1)));
    assert_eq!(shortcut(b'r', false), Some(Action::History(1)));
}

#[test]
fn f_reloads_and_i_takes_the_caret_and_m_exports() {
    assert_eq!(shortcut(b'f', false), Some(Action::Reload));
    // `i` is mudra's insert mode; skiff has no modes, so it is the one thing that mode did first — the
    // caret in the page's first field.
    assert_eq!(shortcut(b'i', false), Some(Action::Focus));
    assert_eq!(shortcut(b'm', false), Some(Action::Export));
}

#[test]
fn y_starts_a_two_key_sequence() {
    // `y` alone is a prefix, not a command: it opens the sequence and the next key names the text.
    assert_eq!(shortcut(b'y', false), Some(Action::Yank));
    assert_eq!(yank(b'y'), Some(Yank::Url));
    assert_eq!(yank(b't'), Some(Yank::Title));
    assert_eq!(yank(b'm'), Some(Yank::MdPath));
    // Any other key is not part of the sequence, and must act as if the `y` had never been pressed: a
    // keystroke whose effect nobody can see reads as a broken keyboard.
    assert_eq!(yank(b'd'), None);
    assert_eq!(yank(b'Y'), None);
}

#[test]
fn z_closes_and_shift_z_closes_without_marking_read() {
    assert_eq!(shortcut(b'z', false), Some(Action::Close));
    assert_eq!(shortcut(b'Z', false), Some(Action::CloseUnread));
    assert_eq!(shortcut(b'X', false), Some(Action::RestoreClosed));
    // Each of these named something skiff does not have, or has somewhere else. A key bound to nothing is
    // worse than a free one, so they are named here rather than forgotten:
    //   `P` switch page        — the strip is that list
    assert_eq!(shortcut(b'P', false), None);
    // `M` goes back to the page a rendered markdown document's frontmatter names.
    assert_eq!(shortcut(b'M', false), Some(Action::OpenSource));
    // `b` got its page half with `/fill_password`.
    assert_eq!(shortcut(b'b', false), Some(Action::FillPassword));
    // `?` is the keymap help overlay now (Shift+/ on a US layout).
    assert_eq!(shortcut(b'?', false), Some(Action::Help));
}

#[test]
fn closing_the_active_tab_lands_on_the_next_tab_not_the_index() {
    // Strip order: [console, p1, p2]. `z` on p1 (active index 1) shows p2, which slides into index 1.
    assert_eq!(next_tab_index(1, 1, 2), 1);
    // `z` on the last page (index 2) shows the previous tab p1.
    assert_eq!(next_tab_index(2, 2, 2), 1);
    // Only the console is left after closing the last page.
    assert_eq!(next_tab_index(1, 1, 1), 0);
    // Closing a tab left of the active one shifts the active index down.
    assert_eq!(next_tab_index(3, 1, 4), 2);
    // Closing a tab right of the active one leaves it where it was.
    assert_eq!(next_tab_index(1, 3, 3), 1);
}

#[test]
fn closing_the_active_tab_follows_the_page_tree() {
    let family = |parent_id: u64, siblings: &[u64], parent_siblings: &[u64]| CloseFamily {
        parent_id,
        siblings: siblings.to_vec(),
        parent_siblings: parent_siblings.to_vec(),
    };
    // Siblings win, picked with the old next-then-previous strip rule.
    assert_eq!(close_target_index(2, &[0, 21, 22, 23], &family(9, &[21, 23], &[40])), 3);
    assert_eq!(close_target_index(2, &[0, 21, 22, 23], &family(9, &[21], &[40])), 1);
    // No sibling open, parent open: jump to the parent.
    assert_eq!(close_target_index(1, &[0, 5, 22, 40], &family(5, &[], &[40])), 1);
    // No sibling, parent closed: jump to the parent's sibling.
    assert_eq!(close_target_index(1, &[0, 30, 40], &family(5, &[], &[30, 40])), 1);
    // No tree candidate open at all: keep the old strip-order rule (closing the last tab goes back).
    assert_eq!(close_target_index(3, &[0, 30, 40], &CloseFamily::default()), 2);
}

#[test]
fn z_closes_a_tab_and_only_an_empty_strip_takes_its_window() {
    assert!(
        closes_window(0),
        "a window with no tabs left closes with its last tab"
    );
    assert!(
        !closes_window(1),
        "a window with its console still open survives"
    );
    assert!(
        !closes_window(2),
        "a two-tab window loses a tab and survives"
    );
}

#[test]
fn the_console_is_never_closed() {
    // The index is a tab like any other, except `z` never closes it: `z` can empty the pages out of a
    // window but never the window out of its console.
    assert!(!closable("skiff://panel/"));
    assert!(!closable("skiff://panel/?surface=tag"));
    assert!(closable("https://example.org"));
    assert!(closable("about:blank"));
}

#[test]
fn p_lists_active_pages_in_the_omnibar() {
    assert_eq!(shortcut(b'p', false), Some(Action::Session(session::PAGES)));
    assert_eq!(shortcut(b'p', true), None);
    assert_eq!(session::PAGES.beside(), session::PAGES);
}

#[test]
fn a_session_beside_the_console_lands_in_a_tab_and_a_sidecar_stays_one() {
    // The console never navigates, so the omnibar's in-place destination becomes a tab there; a hint's
    // instance destination is handled by `/open_in` (console opens a tab rather than loading in place).
    assert_eq!(session::HINT.beside(), session::HINT);
    assert_eq!(session::HINT_TAB.beside(), session::HINT_TAB);
    assert_eq!(session::OMNIBAR.beside(), session::OMNIBAR_TAB);
    assert_eq!(session::OMNIBAR_TAB.beside(), session::OMNIBAR_TAB);
    assert_eq!(session::OMNIBAR_WINDOW.beside(), session::OMNIBAR_WINDOW);
}

#[test]
fn t_is_the_readers_contents_after_the_sidecar_hint_was_retired() {
    // `t` used to open a sidecar with no number; sidecar targets are `<digit>s` only. Now `t` opens
    // the reader's table of contents (a no-op on ordinary pages).
    assert_eq!(shortcut(b't', false), Some(Action::Reader("toc")));
    assert_eq!(shortcut(b't', true), None);
}

#[test]
fn nothing_is_taken_while_a_text_field_is_focused() {
    // The bug this settles: `d` in a search box scrolled the page instead of typing. Every ASCII key,
    // because the table now holds most of the letters and this rule is the only thing between a form and
    // a scroll.
    assert_eq!(take(b'd', false, false, true), None);
    for key in 0..=127u8 {
        assert_eq!(take(key, false, false, true), None, "bare {key}");
        assert_eq!(take(key, true, false, true), None, "alt+{key}");
    }
}

#[test]
fn a_hint_or_omnibar_session_keeps_every_key() {
    // Its labels are the page's to read, so the whole table waits, Alt included.
    for key in 0..=127u8 {
        assert_eq!(take(key, false, true, false), None, "bare {key}");
        assert_eq!(take(key, true, true, false), None, "alt+{key}");
    }
}

#[test]
fn the_table_is_untouched_when_the_page_claims_nothing() {
    assert_eq!(
        take(b'd', false, false, false),
        Some(Action::Scroll(Move::Half(1)))
    );
    assert_eq!(
        take(b'g', false, false, false),
        Some(Action::Scroll(Move::Top))
    );
    assert_eq!(
        take(b's', false, false, false),
        Some(Action::Session(session::HINT))
    );
    assert_eq!(take(b'z', false, false, false), Some(Action::Close));
    assert_eq!(take(b'a', false, false, false), Some(Action::Console));
    assert_eq!(take(b'a', true, false, false), Some(Action::ConsoleMenu));
    assert_eq!(take(b'?', false, false, false), Some(Action::Help));
}
