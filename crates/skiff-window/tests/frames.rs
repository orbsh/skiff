//! A frame is an ordinary request, answered by the same dispatcher a page's verb goes through.
//!
//! These call `app::frame` directly, which is exactly what the UI-thread task does with a frame the
//! daemon pushed. Nothing here touches CEF: the paths tested are the ones that run *before* any browser
//! is asked anything — which is also where a wrong shape would be answered with a panic instead of a
//! refusal.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

#[test]
fn a_focus_frame_naming_no_browser_is_refused_not_panicked() {
    let answer = skiff_window::app::frame(r#"{"verb":"/focus_page","page_id":3,"target_id":"w7"}"#);
    assert!(
        answer.contains(r#""ok":false"#),
        "expected a refusal, got {answer}"
    );
    assert!(answer.contains("no window holds w7"), "{answer}");
}

#[test]
fn a_focus_frame_without_a_target_is_not_ours() {
    // No `target_id` means this request cannot be a raise: the frame is refused rather than answered
    // with a guess at which tab was meant.
    let answer = skiff_window::app::frame(r#"{"verb":"/focus_page","page_id":3}"#);
    assert!(answer.contains(r#""ok":false"#), "{answer}");
    assert!(answer.contains("no window answers"), "{answer}");
}

#[test]
fn a_frame_no_window_understands_says_so() {
    let answer = skiff_window::app::frame(r#"{"verb":"/nav","url":"https://example.org"}"#);
    assert!(answer.contains("no window answers this frame"), "{answer}");
}
