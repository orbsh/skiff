//! skiffd's library half: the pieces that are not about windows.
//!
//! `config` — the three KDL layers (shipped default, user, machine-local), keys and aliases.
//! `os` — the places where the OS is actually asked something: paths, flock, signals.
//! `wm` — the window-manager seam: list windows and raise one (niri today); a capability, not a
//! requirement (docs/ADR-0011-window-instances.md).
//! `verbs` — the request/answer surface, shared by the socket carrier and the console's CEF IPC.
//! `client` — the far end of that socket: how a process that does not own the store reaches it. A
//! window links, registers and sends its verbs through here; nothing in it opens a store.
//! `windows` — the window inventory: which live windows exist, what each holds, and which one a click
//! goes to. The only way a daemon reaches a browser, since windows are clients of this process.
//!
//! The binary in `main.rs` owns the socket and, once CEF is linked, the windows.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn))]

pub mod client;
pub mod config;
pub mod config_kdl;
pub mod delta;
pub mod exec;
pub mod export;
pub mod fill;
pub mod gate;
#[cfg(unix)]
pub mod host;
pub mod http;
pub mod extract;
pub mod pages;
pub mod rules;
pub mod save;
pub mod os;
pub mod rss;
pub mod verbs;
pub mod windows;
pub mod wm;
