//! Windows implementation of the local-connection seam.
//!
//! **Written blind (2026-12-17, on Linux) — verify on Windows and fix only this file.** The
//! abstraction's contract is in `lib.rs`; everything below is an implementation choice that may be
//! replaced without touching callers (loopback TCP is the simplest thing that satisfies the
//! contract; a named pipe on `\\.\pipe\` is the idiomatic upgrade and only this file changes).
//!
//! Mapping: the endpoint `path` on unix is a socket file; here it is a **key**. Its string bytes
//! are hashed (FNV-1a 64-bit) into a port in `20000..30000` on `127.0.0.1`. Consequences:
//!
//! - "nobody is listening" is `connect` failing with `ConnectionRefused` — the same answer a stale
//!   unix socket gives, so `probe`/`alive` read the same;
//! - "already serving" is `bind` failing with `AddrInUse` (port held) — no stale file to remove;
//! - the path is never opened as a file on Windows. `%LOCALAPPDATA%\skiff\run\skiffd.sock` is only
//!   its default spelling; tests pass tempdir paths and get distinct ports by hash.
//! - loopback TCP is reachable by any local process (unix sockets can be protected by directory
//!   permissions). If that matters, swap this module for a named pipe and keep the same API.
//! - Windows Firewall may prompt the first time a process listens; loopback listeners usually do
//!   not. If it does, the named-pipe path avoids it.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};

pub use std::net::TcpStream as Stream;
pub use std::net::TcpListener as Listener;

const PORT_BASE: u16 = 20000;
const PORT_SPAN: u64 = 10000;

/// FNV-1a over the path's UTF-8 spelling, folded into the port window.
fn port_for(path: &Path) -> u16 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    PORT_BASE + (hash % PORT_SPAN) as u16
}

fn addr_for(path: &Path) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port_for(path))
}

pub fn connect(path: &Path) -> io::Result<Stream> {
    TcpStream::connect(addr_for(path))
}

pub fn try_clone(stream: &Stream) -> io::Result<Stream> {
    stream.try_clone()
}

pub fn accept(listener: &Listener) -> io::Result<Stream> {
    listener.accept().map(|(stream, _)| stream)
}

pub fn bind(path: &Path) -> io::Result<Listener> {
    TcpListener::bind(addr_for(path))
}

pub fn default_endpoint(name: &str) -> Result<PathBuf, String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("TEMP"))
        .or_else(|| std::env::var_os("TMP"))
        .ok_or_else(|| {
            "LOCALAPPDATA is not set and no daemon socket is configured".to_string()
        })?;
    Ok(PathBuf::from(root).join("skiff").join("run").join(name))
}
