//! The window layer: CEF's app object, its handlers, and the browsers skiffd owns.
//!
//! Empty on purpose as of 2026-12-14 — this crate exists so that the CEF toolchain is provisioned and
//! proven buildable *before* any window code depends on it. What goes here, in this order (PLAN P2):
//!
//! 1. `cef_execute_process` at the very top of the binary's `main()` — CEF's subprocesses inherit the
//!    executable and must be able to divert before anything else runs.
//! 2. `CefWindowInfo` frameless + `OnStatusMessage` empty (the corner bubble cannot be switched off
//!    from a content script, which is why it is a CEF handler here).
//! 3. `OnPreKeyEvent` taking `z` / `e` / `d` before the page sees them, and `OnLoadError` loading an
//!    internal error page whose keys still work.
//! 4. The swarm/integrated window shapes and the four hint destinations (ADR-0003).
//!
//! The dependency is declared but nothing is called yet; `use cef as _;` keeps that honest instead of
//! inventing an API surface ahead of the first real slice.
#![allow(unused_imports)]
use cef as _;

/// Whether this build carries the window layer at all. `skiffd` can be built without CEF (store,
/// config and socket only); a build with `skiff-window` linked is the one that can open pages.
pub const LINKED: bool = true;
