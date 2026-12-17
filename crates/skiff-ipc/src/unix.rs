//! Unix implementation: an AF_UNIX socket file, one process per endpoint.
//!
//! Nothing here is Linux-only (`cfg(unix)`); the daemon's store/OS layer is where the real
//! Linux-ness lives.

use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

pub use std::os::unix::net::UnixStream as Stream;
pub use std::os::unix::net::UnixListener as Listener;

pub fn connect(path: &Path) -> io::Result<Stream> {
    UnixStream::connect(path)
}

pub fn try_clone(stream: &Stream) -> io::Result<Stream> {
    stream.try_clone()
}

pub fn accept(listener: &Listener) -> io::Result<Stream> {
    listener.accept().map(|(stream, _)| stream)
}

/// Bind the socket file. A file that is there but nobody answers on is stale (a process that died
/// without cleaning up) and is removed; one that answers is `AddrInUse`.
pub fn bind(path: &Path) -> io::Result<Listener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        match UnixStream::connect(path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "endpoint is already serving",
                ));
            }
            Err(_) => std::fs::remove_file(path)?,
        }
    }
    UnixListener::bind(path)
}

pub fn default_endpoint(name: &str) -> Result<PathBuf, String> {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => Ok(PathBuf::from(dir).join(name)),
        None => Err("XDG_RUNTIME_DIR is not set and no daemon socket is configured".into()),
    }
}
