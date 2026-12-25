//! The platform seam for skiff's local connections.
//!
//! The daemon, the browser process and every client speak one shape: a byte stream carrying
//! newline-terminated JSON, addressed by a path. That shape is the whole contract — no call site
//! names a socket API — so the transport is one of the two places the OS shows through (the other is
//! `skiffd::os`).
//!
//! - **Unix** (`unix.rs`): the path is a `UnixStream`/`UnixListener` socket file; a stale file is
//!   removed by [`Listener::bind`] once a connect shows nobody answers; the default endpoint is
//!   `$XDG_RUNTIME_DIR/<name>`.
//! - **Windows** (`windows.rs`): the path is a **key**, not a file. The implementation there maps it
//!   to a loopback TCP port derived from the path's hash (or a named pipe — the module is the only
//!   file that has to change), and the default endpoint is `%LOCALAPPDATA%\skiff\run\<name>`.
//!
//! Callers only ever do: [`Stream::connect`], `set_read_timeout`/`set_write_timeout`,
//! [`Stream::try_clone`], `Read`/`Write`, and [`Listener::bind`]/[`Listener::accept`]. Framing
//! helpers [`write_line`] and [`read_one`] live here so the daemon, the browser process and the tests
//! share one definition of "one JSON line".

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unwrap_in_result, clippy::panic_in_result_fn))]

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;

#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

/// One connection to a local endpoint.
pub struct Stream {
    inner: sys::Stream,
}

impl Stream {
    pub fn connect(path: &Path) -> io::Result<Stream> {
        sys::connect(path).map(|inner| Stream { inner })
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.set_write_timeout(timeout)
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        sys::try_clone(&self.inner).map(|inner| Stream { inner })
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A bound endpoint, accepting connections one at a time.
pub struct Listener {
    inner: sys::Listener,
}

impl Listener {
    /// Bind `path`. A live endpoint already answering there is `AddrInUse` (callers turn that into
    /// their own sentence); a stale unix socket file is removed first. On Windows the path is a key
    /// and there is no file to clean.
    pub fn bind(path: &Path) -> io::Result<Listener> {
        sys::bind(path).map(|inner| Listener { inner })
    }

    pub fn accept(&self) -> io::Result<Stream> {
        sys::accept(&self.inner).map(|inner| Stream { inner })
    }
}

/// Where the daemon (or the browser process) listens by default, under the platform's runtime
/// directory. Endpoint names are caller-chosen (`skiffd.sock`, `skiffd-window.sock`).
///
/// On unix this is the `$XDG_RUNTIME_DIR/<name>` rule; the error is the one the CLI has always
/// printed when the variable is missing.
pub fn default_endpoint(name: &str) -> Result<PathBuf, String> {
    sys::default_endpoint(name)
}

/// One line up, flushed. A request written but left in a buffer is a request nobody received.
pub fn write_line(stream: &mut impl Write, line: &str) -> io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

/// Read exactly one newline-terminated line, a byte at a time.
///
/// Not a `BufReader`: the answer to `/window_register` is followed by frames on the same connection,
/// and a buffered read would swallow the head of the first one into a buffer that is dropped when
/// this function returns. The caller's own reader (where it needs one) is a `BufReader` created once
/// for the connection and kept — see `Lease::watch` and the daemon's `Lines`.
pub fn read_one(stream: &mut impl Read) -> io::Result<String> {
    let mut out: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte)? {
            0 if out.is_empty() => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "end of file",
                ));
            }
            0 => break,
            _ if byte[0] == b'\n' => break,
            _ => out.push(byte[0]),
        }
    }
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_endpoint() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("probe.sock");
        (dir, path)
    }

    #[test]
    fn a_bound_endpoint_accepts_a_line_and_answers_one() {
        let (_dir, path) = a_endpoint();
        let listener = Listener::bind(&path).expect("bind");
        let server = std::thread::spawn(move || {
            let mut stream = listener.accept().expect("accept");
            let line = read_one(&mut stream).expect("request");
            assert_eq!(line, r#"{"hello":1}"#);
            write_line(&mut stream, r#"{"ok":true}"#).expect("answer");
        });
        let mut client = Stream::connect(&path).expect("connect");
        client.set_read_timeout(Some(Duration::from_secs(5))).ok();
        write_line(&mut client, r#"{"hello":1}"#).expect("send");
        assert_eq!(read_one(&mut client).expect("answer"), r#"{"ok":true}"#);
        server.join().expect("server");
    }

    #[test]
    fn a_second_bind_on_a_live_endpoint_is_addr_in_use() {
        let (_dir, path) = a_endpoint();
        let _first = Listener::bind(&path).expect("first bind");
        let err = match Listener::bind(&path) {
            Ok(_) => panic!("a live endpoint must not be bound twice"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse, "{err}");
    }

    #[test]
    fn connecting_to_an_unbound_endpoint_fails() {
        let (_dir, path) = a_endpoint();
        assert!(Stream::connect(&path).is_err());
    }
}
