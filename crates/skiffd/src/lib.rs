//! skiffd's library half: the pieces that are not about windows.
//!
//! `config` — the three KDL layers (shipped default, user, machine-local), keys and aliases.
//! `os` — the places where the OS is actually asked something: paths, flock, signals.
//! `wm` — the window-manager capability the swarm mode uses (niri today); a capability, not a
//! requirement (docs/ADR-0003-window-modes.md).
//! `verbs` — the request/answer surface, shared by the socket carrier and the console's CEF IPC.
//!
//! The binary in `main.rs` owns the socket and, once CEF is linked, the windows.

pub mod config;
pub mod export;
pub mod extract;
pub mod save;
pub mod os;
pub mod verbs;
pub mod wm;
