//! The one thing to check when libcef says "called with invalid version -1": do the sizes our bindings
//! produce match the sizes the distribution's own headers produce? A mismatch means the crate and the
//! binary are not the same API surface, and no amount of defensive coding helps.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn)]

#[test]
fn struct_sizes() {
    use cef::sys::*;
    println!(
        "app={} client={} task={} base={}",
        std::mem::size_of::<_cef_app_t>(),
        std::mem::size_of::<_cef_client_t>(),
        std::mem::size_of::<_cef_task_t>(),
        std::mem::size_of::<cef_base_ref_counted_t>(),
    );
}
