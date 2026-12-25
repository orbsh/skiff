//! What skiff hands CEF, as numbers — the answer to "does our renderer get different text settings
//! from a stock browser?" without a display and without booting CEF: both settings structs are values.
//!
//! Run it with output to read the whole table (it is the `--dump-settings` path, in the form that
//! cannot drift from the code):
//!
//!     cargo test -p skiff-window --test settings -- --nocapture
//!
//! The comparison numbers this asserts the shape of were measured on this machine; a probe page
//! reporting `getComputedStyle(body).fontSize`, the computed size of `<pre>` and `canvas.measureText`
//! widths at `16px sans-serif|serif|monospace` answers 16px / 13px / 410.03 / 376.38 / 518.40 in a
//! skiff collector and the same values in stock Chromium, at dpr 1 and at dpr 1.75. So the zeros
//! below are the stock values, and "restoring 16/13" would be inventing a default CEF does not have.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

use std::path::Path;

use cef::State;
use skiff_window::{app, cef_settings, settings_report};

#[test]
fn every_text_setting_is_cefs_own_default() {
    let browser = app::paper_settings();

    // Font families: empty means "libcef picks", which resolves to the same faces a stock Chromium
    // picks (measured: Liberation Sans / Liberation Serif / Noto Sans Mono, CJK identical).
    for (name, family) in [
        ("standard", &browser.standard_font_family),
        ("fixed", &browser.fixed_font_family),
        ("serif", &browser.serif_font_family),
        ("sans_serif", &browser.sans_serif_font_family),
        ("cursive", &browser.cursive_font_family),
        ("fantasy", &browser.fantasy_font_family),
    ] {
        assert_eq!(
            family.to_string(),
            "",
            "{name} font family must stay empty: libcef's choice is the stock one"
        );
    }

    // Sizes: zero is what CEF's own constructor leaves (it memsets the struct), and libcef turns that
    // back into its WebPreferences defaults — measured as 16px body and 13px `<pre>`.
    assert_eq!(browser.default_font_size, 0, "0 = libcef's default, measured 16px");
    assert_eq!(
        browser.default_fixed_font_size, 0,
        "0 = libcef's default, measured 13px"
    );
    assert_eq!(browser.minimum_font_size, 0);
    assert_eq!(browser.minimum_logical_font_size, 0);
    assert_eq!(browser.default_encoding.to_string(), "", "empty = ISO-8859-1");

    // `STATE_DEFAULT` (0) for every on/off feature: libcef answers, not skiff.
    assert_eq!(browser.javascript, State::DEFAULT);
    assert_eq!(browser.remote_fonts, State::DEFAULT);

    // The two fields we *do* set, and the reasons they are set: paper instead of transparent black,
    // and no windowless frame rate for a browser that has a real window.
    assert_eq!(browser.background_color, 0xFFFF_FFFF);
    assert_eq!(browser.windowless_frame_rate, 0);
}

#[test]
fn the_process_settings_add_no_switch_and_no_font() {
    let dist = Path::new("/nonexistent/cef");
    let exe = Path::new("/nonexistent/skiffd");
    let cache = Path::new("/nonexistent/cache");

    let window = cef_settings(dist, exe, cache, false);
    let offscreen = cef_settings(dist, exe, cache, true);

    // 0 = the command line is *not* disabled, so the switches CEF sees are the ones we pass in
    // `MainArgs` — `std::env::args()` plus `--proxy-server` from `SKIFF_PROXY`. Nothing else, ever:
    // no `--force-device-scale-factor`, `--high-dpi-support`, `--disable-lcd-text` or
    // `--font-render-hinting` appears in this tree or in `~/.config/skiff/config.kdl`.
    assert_eq!(window.command_line_args_disabled, 0);
    // The window/offscreen difference is one flag: a windowless browser may exist only when the
    // process said so before `initialize`.
    assert_eq!(window.windowless_rendering_enabled, 0);
    assert_eq!(offscreen.windowless_rendering_enabled, 1);

    // Printed, not asserted: the whole table, so "what do we hand CEF" is one command away.
    println!("{}", settings_report(dist, exe, cache, true));
}
