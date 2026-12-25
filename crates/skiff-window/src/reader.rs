//! `skiff://reader/` — the document reading surface (ADR-0012).
//!
//! A book is still an ordinary page row whose url is the document address (`file:///…/a.pdf`,
//! `https://…/paper.pdf`, `file:///…/note.md`). Opening that address does not load the raw document into the tab; the
//! browser process registers it in a small document registry and loads `skiff://reader/?doc=<id>`,
//! a page skiff itself serves (shell assets embedded beside the console dist, document bytes under
//! `/doc/<id>/…`). Keeping the shell and the document bytes on one host is what makes the reader
//! page's scripts, status bar, rail and find bar see the document as their own page.
//!
//! Local documents are read from disk with `Range` support. Remote documents are fetched once in
//! the browser process through CEF's `URLRequest` on the profile's global request context (so
//! cookies, the proxy switch and the disk cache are the session's); while the fetch runs the shell
//! polls `/doc/<id>/meta` for its state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use cef::*;
use rust_embed::RustEmbed;

use crate::ipc;

/// The scheme host the reader lives on. Same scheme as the console (`skiff`) so one registration
/// covers both; a different host so the origins (storage, styles, CSP) stay separate.
pub const HOST: &str = "reader";
pub const PREFIX: &str = "skiff://reader/";

/// Documents above this size are refused for remote fetches (`Phase 1 fetches the whole body`).
const MAX_REMOTE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Epub,
    Md,
}

impl Kind {
    pub fn of(url: &str) -> Option<Self> {
        let path = strip_query(url);
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".pdf") {
            Some(Kind::Pdf)
        } else if lower.ends_with(".epub") {
            Some(Kind::Epub)
        } else if lower.ends_with(".md") {
            Some(Kind::Md)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Pdf => "pdf",
            Kind::Epub => "epub",
            Kind::Md => "md",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Kind::Pdf => "application/pdf",
            Kind::Epub => "application/epub+zip",
            Kind::Md => "text/markdown",
        }
    }
}

/// A `read --raw` url: the document fragment carries `skiff-raw` and must load in Chromium's own
/// viewer instead of the reader shell (ADR-0012 escape hatch for PDF forms/JS).
pub fn is_raw_marker(url: &str) -> bool {
    let Some((_, fragment)) = url.split_once('#') else {
        return false;
    };
    fragment.split('&').any(|part| part == "skiff-raw")
}

/// A document address: `.pdf` / `.epub` / `.md` path suffix, query and fragment ignored.
pub fn is_document_url(url: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
        return false;
    }
    if is_raw_marker(url) {
        return false;
    }
    Kind::of(url).is_some()
}

fn strip_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

/// Percent-decode a `file://` URL path into a filesystem path.
fn file_url_to_path(url: &str) -> Option<std::path::PathBuf> {
    // A fragment names a reading position (`#skiff=…`), not part of the file name.
    let url = url.split('#').next().unwrap_or(url);
    let rest = url.strip_prefix("file://")?;
    // `file:///path` → `/path`; `file://localhost/path` → `/path`; `file://host/path` unsupported.
    let path = if rest.starts_with('/') {
        rest
    } else {
        let after = rest.strip_prefix("localhost/")?;
        return Some(decode_percent(&format!("/{after}")).into());
    };
    Some(decode_percent(path).into())
}

fn decode_percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The result of a remote fetch, filled by the `URLRequest` client.
enum Fetched {
    Loading,
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

struct Remote {
    /// The MIME type the server answered with, when it differs from the suffix's guess.
    mime: Mutex<String>,
    state: Mutex<Fetched>,
    /// Bytes are collected here before the fetch completes.
    buffer: Mutex<Vec<u8>>,
    overflow: Mutex<bool>,
}

enum Source {
    Local(std::path::PathBuf),
    /// Remote EPUB: the zip needs random access over the whole archive, so it is fetched once.
    Remote(Remote),
    /// Remote PDF: bytes are requested on demand with HTTP Range through CEF's URLRequest
    /// (same profile cookies/proxy), so a large book opens without waiting for the whole download.
    RemoteStreaming,
    Unsupported(String),
}

struct Doc {
    id: u64,
    url: String,
    kind: Kind,
    source: Source,
    /// The page row this markdown view belongs to (0 for an ordinary document). A page's captured
    /// markdown (`<data>/pages/<id>/index.md`) opens through the same shell with the page url as
    /// `url`, so `/page_open` keeps naming the page row; this field says the view is that markdown.
    page_id: u64,
    /// A title for the reader shell (captured pages carry one in `index.yaml`); empty = derive
    /// from the url's last segment.
    title: String,
}

struct Registry {
    next: u64,
    docs: HashMap<u64, Arc<Doc>>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            next: 0,
            docs: HashMap::new(),
        })
    })
}

/// The url to load in a tab for `url`: the reader shell when this is a document, else `url` itself.
///
/// Registers the document once per address; a second open of the same book reuses the registry
/// entry (and its fetched bytes). Remote sources start their fetch here, on the UI thread, on the
/// profile's global request context.
pub fn open_url(url: &str) -> String {
    if !is_document_url(url) {
        return url.to_string();
    }
    let Some(kind) = Kind::of(url) else {
        return url.to_string();
    };
    let mut reg = match registry().lock() {
        Ok(reg) => reg,
        Err(_) => return url.to_string(),
    };
    if let Some(id) = reg
        .docs
        .values()
        .find(|doc| doc.url == url)
        .map(|doc| doc.id)
    {
        return format!("{PREFIX}?doc={id}");
    }
    reg.next += 1;
    let id = reg.next;
    let source = if let Some(path) = file_url_to_path(url) {
        Source::Local(path)
    } else if url.starts_with("http://") || url.starts_with("https://") {
        if kind == Kind::Pdf {
            Source::RemoteStreaming
        } else {
            Source::Remote(Remote {
                mime: Mutex::new(String::new()),
                state: Mutex::new(Fetched::Loading),
                buffer: Mutex::new(Vec::new()),
                overflow: Mutex::new(false),
            })
        }
    } else {
        Source::Unsupported(url.to_string())
    };
    let doc = Arc::new(Doc {
        id,
        url: url.to_string(),
        kind,
        source,
        page_id: 0,
        title: String::new(),
    });
    reg.docs.insert(id, Arc::clone(&doc));
    drop(reg);
    if matches!(doc.source, Source::Remote(_)) {
        start_fetch(&doc);
    }
    format!("{PREFIX}?doc={id}")
}

/// The reader view for a page's captured markdown (`<data>/pages/<id>/index.md`): a local markdown
/// document whose `url` stays the page's original address, so the row identity (`/page_open`) and
/// `document_url_of_reader` name the page, not the file.
pub fn open_page_md(page_id: u64, page_url: &str, path: &std::path::Path, title: &str) -> String {
    let mut reg = match registry().lock() {
        Ok(reg) => reg,
        Err(_) => return format!("{PREFIX}?doc=0"),
    };
    if let Some(id) = reg
        .docs
        .values()
        .find(|doc| doc.page_id == page_id && doc.url == page_url)
        .map(|doc| doc.id)
    {
        return format!("{PREFIX}?doc={id}");
    }
    reg.next += 1;
    let id = reg.next;
    let doc = Arc::new(Doc {
        id,
        url: page_url.to_string(),
        kind: Kind::Md,
        source: Source::Local(path.to_path_buf()),
        page_id,
        title: title.to_string(),
    });
    reg.docs.insert(id, Arc::clone(&doc));
    drop(reg);
    format!("{PREFIX}?doc={id}")
}

/// The page id behind a captured-markdown reader view, if this is one.
pub fn page_id_of_view(url: &str) -> Option<u64> {
    let rest = url.strip_prefix(PREFIX)?;
    let query = rest.split(['?', '#']).nth(1).unwrap_or("");
    let id = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("doc="))?
        .parse::<u64>()
        .ok()?;
    doc(id).map(|doc| doc.page_id).filter(|pid| *pid != 0)
}

/// Translate a url for background capture: a document renders through its reader shell, so the
/// off-screen collector gets a page with the same reader the tab would show.
pub fn capture_url(url: &str) -> String {
    open_url(url)
}

/// The document address behind a `skiff://reader/?doc=<id>` view URL, if it names one.
pub fn document_url_of_reader(url: &str) -> Option<String> {
    let rest = url.strip_prefix("skiff://reader/")?;
    let query = rest.split(['?', '#']).nth(1).unwrap_or("");
    let id = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("doc="))?
        .parse::<u64>()
        .ok()?;
    doc(id).map(|doc| doc.url.clone())
}

fn doc(id: u64) -> Option<Arc<Doc>> {
    registry()
        .lock()
        .ok()
        .and_then(|reg| reg.docs.get(&id).cloned())
}

// ------------------------------- remote fetch -------------------------------

fn start_fetch(doc: &Arc<Doc>) {
    let Some(mut req) = request_create() else {
        fail_remote(doc, "request_create failed".into());
        return;
    };
    req.set_url(Some(&CefString::from(doc.url.as_str())));
    req.set_method(Some(&CefString::from("GET")));
    let mut client = FetchClient::new(Arc::clone(doc));
    let mut ctx = request_context_get_global_context();
    let started = urlrequest_create(Some(&mut req), Some(&mut client), ctx.as_mut());
    if started.is_none() {
        fail_remote(doc, "urlrequest_create failed".into());
    }
}

fn fail_remote(doc: &Doc, why: String) {
    if let Source::Remote(remote) = &doc.source
        && let Ok(mut state) = remote.state.lock()
    {
        *state = Fetched::Failed(why);
    }
}

wrap_urlrequest_client! {
    struct FetchClient {
        doc: Arc<Doc>,
    }

    impl UrlrequestClient {
        #[allow(unsafe_code)]
        fn on_download_data(
            &self,
            _request: Option<&mut Urlrequest>,
            data: *const u8,
            data_length: usize,
        ) {
            let Source::Remote(remote) = &self.doc.source else {
                return;
            };
            if data.is_null() || data_length == 0 {
                return;
            }
            // SAFETY: CEF owns `data` for `data_length` bytes for the duration of this callback.
            let bytes = unsafe { std::slice::from_raw_parts(data, data_length) };
            let Ok(mut buffer) = remote.buffer.lock() else {
                return;
            };
            if buffer.len().saturating_add(bytes.len()) > MAX_REMOTE_BYTES {
                if let Ok(mut over) = remote.overflow.lock() {
                    *over = true;
                }
                return;
            }
            buffer.extend_from_slice(bytes);
        }

        fn on_download_progress(
            &self,
            _request: Option<&mut Urlrequest>,
            _current: i64,
            _total: i64,
        ) {
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let Source::Remote(remote) = &self.doc.source else {
                return;
            };
            let overflow = remote.overflow.lock().map(|o| *o).unwrap_or(false);
            let status = request
                .as_ref()
                .and_then(|r| r.response())
                .map(|r| r.status())
                .unwrap_or(0);
            let mime = request
                .as_ref()
                .and_then(|r| r.response())
                .map(|r| ipc::userfree_to_string(&r.mime_type()))
                .unwrap_or_default();
            if !mime.is_empty()
                && let Ok(mut slot) = remote.mime.lock()
            {
                *slot = mime;
            }
            let result = if overflow {
                Fetched::Failed(format!(
                    "document is larger than {} MiB",
                    MAX_REMOTE_BYTES / (1024 * 1024)
                ))
            } else if !(200..300).contains(&status) {
                Fetched::Failed(format!(
                    "remote document answered HTTP {status} (or no response)"
                ))
            } else {
                let bytes = remote.buffer.lock().map(|b| b.clone()).unwrap_or_default();
                if bytes.is_empty() {
                    Fetched::Failed("remote document was empty".into())
                } else {
                    Fetched::Ready(Arc::new(bytes))
                }
            };
            if let Ok(mut state) = remote.state.lock() {
                *state = result;
            }
        }
    }
}

// ------------------------------- scheme handler -------------------------------

#[derive(RustEmbed)]
#[folder = "../skiff-panel/ui/reader/"]
struct ShellAssets;

#[derive(RustEmbed)]
#[folder = "../skiff-panel/ui/vendor/pdfjs/"]
#[exclude = "*.map"]
struct PdfAssets;

fn lookup_asset(asset: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    if let Some(file) = ShellAssets::get(asset) {
        return Some(file.data);
    }
    PdfAssets::get(asset).map(|file| file.data)
}

fn mime(path: &str) -> (&'static str, bool) {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "html" | "htm" => ("text/html", true),
        "js" | "mjs" => ("text/javascript", true),
        "css" => ("text/css", true),
        "json" => ("application/json", true),
        "svg" => ("image/svg+xml", true),
        "png" => ("image/png", false),
        "wasm" => ("application/wasm", false),
        "woff2" => ("font/woff2", false),
        "ttf" => ("font/ttf", false),
        "otf" => ("font/otf", false),
        "pfb" => ("application/octet-stream", false),
        "bcmap" => ("application/octet-stream", false),
        "icc" => ("application/vnd.iccprofile", false),
        _ => ("application/octet-stream", false),
    }
}

/// Route a `skiff://reader/…` request. Called by the shared `skiff` factory after the host check.
pub fn create(url: &str) -> ResourceHandler {
    crate::trace(&format!("reader: {url}"));
    let raw_path = url
        .strip_prefix(PREFIX)
        .or_else(|| url.strip_prefix("skiff://reader"))
        .unwrap_or(url);
    let query = raw_path
        .split_once('?')
        .map(|(_, q)| q.split('#').next().unwrap_or(""))
        .unwrap_or("");
    let range = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("range="))
        .and_then(parse_range_spec);
    let path = raw_path.split(['?', '#']).next().unwrap_or("");
    let path = path.trim_start_matches('/');

    // Document bytes and metadata: `/doc/<id>/<entry>`.
    if let Some(rest) = path.strip_prefix("doc/") {
        let mut parts = rest.splitn(2, '/');
        let id_text = parts.next().unwrap_or("");
        let entry = parts.next().unwrap_or("meta");
        let Ok(id) = id_text.parse::<u64>() else {
            return error(404, "no such document");
        };
        let Some(doc) = doc(id) else {
            return error(404, "no such document");
        };
        if entry == "meta" || entry.is_empty() {
            return meta_resource(&doc);
        }
        return doc_resource(doc, entry, range);
    }

    // Shell assets: `/` → index.html, `/pdf.mjs` → embedded file.
    let asset = if path.is_empty() { "index.html" } else { path };
    let Some(data) = lookup_asset(asset) else {
        return error(404, &format!("not in the reader: {asset}"));
    };
    let (mime, text) = mime(asset);
    let mut headers = vec![
        ("Cache-Control".to_string(), "no-store".to_string()),
        ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
    ];
    if asset == "index.html" {
        // Markdown documents render in this shell: their relative local images come through the
        // same-origin `/doc/<id>/asset/` route, while remote images follow `reader { remoteAssets }`
        // like EPUB's remote-asset switch.
        let remote = if crate::app::reader_remote_assets() {
            " https: http:"
        } else {
            ""
        };
        let policy = format!(
            "default-src 'self' data: blob:; img-src 'self' data: blob:{remote}; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; worker-src 'self' blob:; frame-src 'self'"
        );
        headers.push(("Content-Security-Policy".to_string(), policy));
    }
    resource(200, mime, text, data.into_owned(), headers, None)
}

fn meta_resource(doc: &Doc) -> ResourceHandler {
    let (state, mime, error) = match &doc.source {
        Source::Local(path) => {
            if path.is_file() {
                ("ready", String::new(), String::new())
            } else {
                (
                    "missing",
                    String::new(),
                    format!("{} not found", path.display()),
                )
            }
        }
        Source::Remote(remote) => {
            let (state, error) = match remote.state.lock() {
                Ok(guard) => match &*guard {
                    Fetched::Loading => ("loading", String::new()),
                    Fetched::Ready(_) => ("ready", String::new()),
                    Fetched::Failed(why) => ("failed", why.clone()),
                },
                Err(_) => ("failed", "document state unavailable".to_string()),
            };
            let mime = remote.mime.lock().map(|m| m.clone()).unwrap_or_default();
            (state, mime, error)
        }
        Source::RemoteStreaming => ("ready", doc.kind.mime().to_string(), String::new()),
        Source::Unsupported(url) => (
            "failed",
            String::new(),
            format!("unsupported document source {url}"),
        ),
    };
    let title = if doc.title.is_empty() {
        title_of(&doc.url)
    } else {
        doc.title.clone()
    };
    let body = serde_json::json!({
        "id": doc.id,
        "url": doc.url,
        "kind": doc.kind.as_str(),
        "state": state,
        "mime": mime,
        "error": error,
        "title": title,
        "local": matches!(doc.source, Source::Local(_)),
        "page_md": doc.page_id != 0,
    })
    .to_string();
    resource(
        200,
        "application/json",
        true,
        body.into_bytes(),
        vec![
            ("Cache-Control".into(), "no-store".into()),
            ("Access-Control-Allow-Origin".into(), "*".into()),
        ],
        None,
    )
}

fn title_of(url: &str) -> String {
    let path = strip_query(url);
    let last = path.rsplit('/').next().unwrap_or(path);
    if last.is_empty() {
        url.to_string()
    } else {
        decode_percent(last)
    }
}

fn parse_range_spec(spec: &str) -> Option<(u64, u64)> {
    let (a, b) = spec.trim().split_once('-')?;
    let start = a.parse::<u64>().ok()?;
    let end = b.parse::<u64>().ok()?;
    if end < start {
        None
    } else {
        Some((start, end))
    }
}

fn chunk_resource(mime: &str, bytes: Vec<u8>, total: u64) -> ResourceHandler {
    resource(
        200,
        mime,
        false,
        bytes,
        vec![
            ("Cache-Control".into(), "no-store".into()),
            ("Access-Control-Allow-Origin".into(), "*".into()),
            ("X-Skiff-Total".into(), total.to_string()),
        ],
        None,
    )
}

fn doc_resource(doc: Arc<Doc>, entry: &str, range: Option<(u64, u64)>) -> ResourceHandler {
    if doc.kind == Kind::Epub {
        return epub_resource(&doc, entry);
    }
    if doc.kind == Kind::Md
        && let Some(rel) = entry.strip_prefix("asset/")
    {
        return md_asset_resource(&doc, rel);
    }
    if entry != "file" && !entry.is_empty() {
        return error(404, "no such document entry");
    }
    match &doc.source {
        Source::Local(path) => {
            let Ok(file) = std::fs::File::open(path) else {
                return error(404, &format!("cannot open {}", path.display()));
            };
            let Ok(meta) = file.metadata() else {
                return error(500, "cannot stat document");
            };
            let total = meta.len();
            if let Some((start, end)) = range {
                if start >= total {
                    return error(416, "range not satisfiable");
                }
                let end = end.min(total - 1);
                let len = (end - start + 1) as usize;
                use std::os::unix::fs::FileExt;
                let mut buf = vec![0u8; len];
                let mut done = 0usize;
                while done < len {
                    match file.read_at(&mut buf[done..], start + done as u64) {
                        Ok(0) => break,
                        Ok(n) => done += n,
                        Err(e) => return error(500, &format!("cannot read document: {e}")),
                    }
                }
                buf.truncate(done);
                return chunk_resource(doc.kind.mime(), buf, total);
            }
            resource(
                200,
                doc.kind.mime(),
                false,
                Vec::new(),
                vec![
                    ("Accept-Ranges".into(), "bytes".into()),
                    ("Cache-Control".into(), "no-store".into()),
                    ("Access-Control-Allow-Origin".into(), "*".into()),
                ],
                Some((std::sync::Arc::new(file), total)),
            )
        }
        Source::Remote(remote) => match remote.state.lock().map(|s| match &*s {
            Fetched::Loading => 0,
            Fetched::Ready(bytes) => {
                if bytes.is_empty() {
                    2
                } else {
                    1
                }
            }
            Fetched::Failed(_) => 2,
        }) {
            Ok(0) => error(503, "document is still loading"),
            Ok(1) => {
                let bytes = match remote.state.lock() {
                    Ok(state) => match &*state {
                        Fetched::Ready(bytes) => bytes.clone(),
                        _ => return error(503, "document is still loading"),
                    },
                    Err(_) => return error(500, "document state unavailable"),
                };
                let mime = remote
                    .mime
                    .lock()
                    .map(|m| {
                        if m.is_empty() {
                            doc.kind.mime().to_string()
                        } else {
                            m.clone()
                        }
                    })
                    .unwrap_or_else(|_| doc.kind.mime().to_string());
                resource_lifetime(
                    200,
                    &mime,
                    bytes.to_vec(),
                    vec![
                        ("Cache-Control".into(), "no-store".into()),
                        ("Access-Control-Allow-Origin".into(), "*".into()),
                    ],
                )
            }
            _ => error(502, "remote document fetch failed"),
        },
        Source::RemoteStreaming => stream_resource(doc, range),
        Source::Unsupported(url) => error(400, &format!("unsupported document source {url}")),
    }
}

/// A relative image in a local markdown document: served from the document's own directory.
///
/// Chromium will not load `file:` subresources from a custom-scheme page, so the reader shell asks
/// for them here. Image types only, and the canonical path must stay under the document's directory
/// (a `..#other/x.png` is refused) — the same confinement EPUB gets from its zip.
fn md_asset_resource(doc: &Doc, rel: &str) -> ResourceHandler {
    let Source::Local(path) = &doc.source else {
        return error(404, "no local markdown asset");
    };
    let Some(norm) = normalize_zip_path(rel) else {
        return error(404, "no such document entry");
    };
    let (mime, _, _) = epub_entry_mime(&norm);
    if !mime.starts_with("image/") {
        return error(404, "unsupported markdown asset");
    }
    let Some(dir) = path.parent() else {
        return error(404, "document has no directory");
    };
    let Ok(base) = std::fs::canonicalize(dir) else {
        return error(404, "cannot read document directory");
    };
    let Ok(target) = std::fs::canonicalize(dir.join(&norm)) else {
        return error(404, "no such document asset");
    };
    if !target.starts_with(&base) {
        return error(403, "asset outside document directory");
    }
    let Ok(meta) = std::fs::metadata(&target) else {
        return error(404, "no such document asset");
    };
    if !meta.is_file() {
        return error(404, "no such document asset");
    }
    if meta.len() > MAX_EPUB_ENTRY_BYTES {
        return error(413, "document asset too large");
    }
    let Ok(bytes) = std::fs::read(&target) else {
        return error(500, "cannot read document asset");
    };
    resource_lifetime(
        200,
        mime,
        bytes,
        vec![
            ("Cache-Control".into(), "no-store".into()),
            ("Access-Control-Allow-Origin".into(), "*".into()),
            ("X-Content-Type-Options".into(), "nosniff".into()),
        ],
    )
}

fn error(status: i32, message: &str) -> ResourceHandler {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>reader error</title>\
         <body style=\"font:16px sans-serif;padding:32px\"><p>{status}</p><p>{message}</p>"
    );
    resource(
        status,
        "text/html",
        true,
        body.into_bytes(),
        vec![("Cache-Control".into(), "no-store".into())],
        None,
    )
}

// ------------------------------- EPUB entries -------------------------------

/// Uncompressed entry cap: an EPUB chapter/image above this is refused instead of ballooning the
/// browser process (zip bombs).
const MAX_EPUB_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Normalise an archive path: percent-decode, collapse `//`/`./`, refuse `..`, backslashes and NUL.
/// Both the request path and the archive entry names go through this, so the lookup is exact.
fn normalize_zip_path(raw: &str) -> Option<String> {
    let decoded = decode_percent(raw);
    if decoded.contains('\0') || decoded.contains('\\') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn epub_entry_mime(path: &str) -> (&'static str, bool, bool) {
    // (mime, text/charset, wants document CSP)
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "xhtml" | "xht" => ("application/xhtml+xml", true, true),
        "html" | "htm" => ("text/html", true, true),
        "css" => ("text/css", true, true),
        "js" | "mjs" => ("text/javascript", true, false),
        "xml" | "opf" | "ncx" => ("application/xml", true, false),
        "svg" => ("image/svg+xml", true, true),
        "png" => ("image/png", false, false),
        "jpg" | "jpeg" => ("image/jpeg", false, false),
        "gif" => ("image/gif", false, false),
        "webp" => ("image/webp", false, false),
        "avif" => ("image/avif", false, false),
        "woff" => ("font/woff", false, false),
        "woff2" => ("font/woff2", false, false),
        "ttf" => ("font/ttf", false, false),
        "otf" => ("font/otf", false, false),
        _ => ("application/octet-stream", false, false),
    }
}

fn epub_resource(doc: &Doc, entry: &str) -> ResourceHandler {
    let Some(norm) = normalize_zip_path(entry) else {
        return error(404, "no such document entry");
    };
    let (mime, text, csp) = epub_entry_mime(&norm);
    let mut headers = vec![
        ("Cache-Control".to_string(), "no-store".to_string()),
        ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
        ("X-Content-Type-Options".to_string(), "nosniff".to_string()),
    ];
    if csp {
        // Book XHTML/CSS is data: scripts cannot run, remote assets are blocked by default, inline
        // styles stay allowed because books style chapters inline. The reader.remoteAssets setting
        // opens the remote half while keeping script-src 'none'. (ADR-0012)
        let policy = if crate::app::reader_remote_assets() {
            "script-src 'none'; default-src 'self' data: blob: https: http:; style-src 'self' 'unsafe-inline' https: http:"
        } else {
            "script-src 'none'; default-src 'self' data: blob:; style-src 'self' 'unsafe-inline'"
        };
        headers.push(("Content-Security-Policy".to_string(), policy.to_string()));
    }

    match &doc.source {
        Source::Local(path) => {
            let Ok(file) = std::fs::File::open(path) else {
                return error(404, &format!("cannot open {}", path.display()));
            };
            let Ok(mut archive) = zip::ZipArchive::new(file) else {
                return error(422, "document is not a valid EPUB archive");
            };
            epub_archive_entry(&mut archive, &norm, mime, text, headers)
        }
        Source::Remote(remote) => {
            let bytes = match remote.state.lock() {
                Ok(state) => match &*state {
                    Fetched::Loading => return error(503, "document is still loading"),
                    Fetched::Failed(why) => {
                        return error(502, &format!("document fetch failed: {why}"));
                    }
                    Fetched::Ready(bytes) => bytes.clone(),
                },
                Err(_) => return error(500, "document state unavailable"),
            };
            let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes.as_slice()))
            else {
                return error(422, "document is not a valid EPUB archive");
            };
            epub_archive_entry(&mut archive, &norm, mime, text, headers)
        }
        Source::RemoteStreaming => error(400, "remote EPUB must be fetched as a whole"),
        Source::Unsupported(url) => error(400, &format!("unsupported document source {url}")),
    }
}

fn epub_archive_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    norm: &str,
    mime: &str,
    text: bool,
    headers: Vec<(String, String)>,
) -> ResourceHandler {
    let name = {
        let mut found = None;
        for name in archive.file_names() {
            if let Ok(name) = name
                && normalize_zip_path(&name).as_deref() == Some(norm)
            {
                found = Some(name.into_owned());
                break;
            }
        }
        found
    };
    let Some(name) = name else {
        return error(404, &format!("no such EPUB entry: {norm}"));
    };
    let Ok(mut file) = archive.by_name(&name) else {
        return error(500, "cannot read EPUB entry");
    };
    if file.size() > MAX_EPUB_ENTRY_BYTES {
        return error(413, "EPUB entry is too large");
    }
    let mut body = Vec::new();
    if let Err(why) = std::io::Read::read_to_end(&mut file, &mut body) {
        return error(500, &format!("cannot decompress EPUB entry: {why}"));
    }
    resource(200, mime, text, body, headers, None)
}

// ------------------------------- remote PDF stream -------------------------------

/// One `doc/<id>/file` request for a remote PDF: the handler issues a CEF URLRequest for the
/// requested byte range on the shared profile context, buffers only that response, then serves it
/// synchronously to CEF. PDF.js asks for small ranges (header, xref, pages), so a large remote book
/// opens without downloading the whole file.
struct StreamState {
    data: Vec<u8>,
    status: i32,
    mime: String,
    /// Full document length parsed from the upstream `Content-Range` (or Content-Length for a 200).
    total: Option<i64>,
    content_length: i64,
    overflow: bool,
    done: bool,
    cancelled: bool,
    open_cb: Option<Callback>,
    pos: u64,
    doc_url: String,
    range: Option<(u64, u64)>,
}

fn content_range_length(value: &str) -> Option<i64> {
    let after = value.trim().strip_prefix("bytes ")?;
    let (range, _total) = after.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.trim().parse::<i64>().ok()?;
    let end = end.trim().parse::<i64>().ok()?;
    if end < start {
        None
    } else {
        Some(end - start + 1)
    }
}

fn content_range_total(value: &str) -> Option<i64> {
    let after = value.trim().strip_prefix("bytes ")?;
    let (_range, total) = after.split_once('/')?;
    total.trim().parse::<i64>().ok()
}

fn finish_stream(
    state: &Arc<Mutex<StreamState>>,
    status: i32,
    mime: String,
    total: Option<i64>,
    content_length: i64,
    body: Vec<u8>,
) {
    let cb = {
        let Ok(mut st) = state.lock() else { return };
        st.status = status;
        if !mime.is_empty() {
            st.mime = mime;
        }
        st.total = total;
        st.content_length = content_length;
        st.data = body;
        st.done = true;
        st.open_cb.take()
    };
    if let Some(cb) = cb {
        continue_on_io(cb);
    }
}

wrap_task! {
    struct ContinueStream {
        cb: Callback,
    }

    impl Task {
        fn execute(&self) {
            self.cb.cont();
        }
    }
}

fn continue_on_io(cb: Callback) {
    let mut task = ContinueStream::new(cb);
    post_delayed_task(ThreadId::IO, Some(&mut task), 0);
}

fn start_stream_request(state: Arc<Mutex<StreamState>>, url: &str, range: Option<&str>) {
    let Some(mut req) = request_create() else {
        finish_stream(&state, 502, String::new(), None, 0, Vec::new());
        return;
    };
    req.set_url(Some(&CefString::from(url)));
    req.set_method(Some(&CefString::from("GET")));
    if let Some(range) = range {
        req.set_header_by_name(
            Some(&CefString::from("Range")),
            Some(&CefString::from(range)),
            1,
        );
    }
    let mut client = StreamClient::new(Arc::clone(&state));
    let mut ctx = request_context_get_global_context();
    if urlrequest_create(Some(&mut req), Some(&mut client), ctx.as_mut()).is_none() {
        finish_stream(&state, 502, String::new(), None, 0, Vec::new());
    }
}

wrap_task! {
    struct StartStream {
        state: Arc<Mutex<StreamState>>,
        url: String,
        range: Option<String>,
    }

    impl Task {
        fn execute(&self) {
            start_stream_request(Arc::clone(&self.state), &self.url, self.range.as_deref());
        }
    }
}

wrap_urlrequest_client! {
    struct StreamClient {
        state: Arc<Mutex<StreamState>>,
    }

    impl UrlrequestClient {
        #[allow(unsafe_code)]
        fn on_download_data(
            &self,
            _request: Option<&mut Urlrequest>,
            data: *const u8,
            data_length: usize,
        ) {
            if data.is_null() || data_length == 0 {
                return;
            }
            // SAFETY: CEF owns `data` for `data_length` bytes for the duration of this callback.
            let bytes = unsafe { std::slice::from_raw_parts(data, data_length) };
            let Ok(mut st) = self.state.lock() else {
                return;
            };
            if st.cancelled || st.overflow {
                return;
            }
            if st.data.len().saturating_add(bytes.len()) > MAX_REMOTE_BYTES {
                st.overflow = true;
                return;
            }
            st.data.extend_from_slice(bytes);
        }

        fn on_download_progress(
            &self,
            _request: Option<&mut Urlrequest>,
            _current: i64,
            _total: i64,
        ) {
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let cb = {
                let Ok(mut st) = self.state.lock() else {
                    return;
                };
                let response = request.and_then(|r| r.response());
                let upstream_status = response.as_ref().map(|r| r.status()).unwrap_or(0);
                let mime = response
                    .as_ref()
                    .map(|r| ipc::userfree_to_string(&r.mime_type()))
                    .unwrap_or_default();
                let content_range = response
                    .as_ref()
                    .map(|r| {
                        ipc::userfree_to_string(
                            &r.header_by_name(Some(&CefString::from("content-range"))),
                        )
                    })
                    .unwrap_or_default();
                let content_length_header = response
                    .as_ref()
                    .map(|r| {
                        ipc::userfree_to_string(
                            &r.header_by_name(Some(&CefString::from("content-length"))),
                        )
                    })
                    .unwrap_or_default();
                let mut length = content_length_header.trim().parse::<i64>().ok();
                if length.is_none() && upstream_status == 206 {
                    length = content_range_length(&content_range);
                }
                let overflow = st.overflow;
                let ok = (200..300).contains(&upstream_status) && !overflow;
                st.status = if overflow {
                    413
                } else if upstream_status == 0 {
                    502
                } else if ok {
                    200
                } else {
                    upstream_status
                };
                if !ok {
                    st.data.clear();
                }
                if !mime.is_empty() {
                    st.mime = mime;
                }
                st.total = if upstream_status == 206 {
                    content_range_total(&content_range).or(length)
                } else {
                    length
                };
                st.content_length = if ok {
                    st.data.len() as i64
                } else {
                    0
                };
                st.done = true;
                st.open_cb.take()
            };
            if let Some(cb) = cb {
                continue_on_io(cb);
            }
        }
    }
}

wrap_resource_handler! {
    struct StreamHandler {
        state: Arc<Mutex<StreamState>>,
    }
    impl ResourceHandler {
        fn open(
            &self,
            request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            callback: Option<&mut Callback>,
        ) -> i32 {
            let (range, doc_url) = {
                let Ok(st) = self.state.lock() else { return 0 };
                let range = match st.range {
                    Some((start, end)) => format!("bytes={start}-{end}"),
                    None => request
                        .as_ref()
                        .map(|r| {
                            ipc::userfree_to_string(
                                &r.header_by_name(Some(&CefString::from("range"))),
                            )
                        })
                        .unwrap_or_default(),
                };
                (range.trim().to_string(), st.doc_url.clone())
            };
            if let Some(cb) = callback
                && let Ok(mut st) = self.state.lock() {
                    st.open_cb = Some(cb.clone());
                }
            if let Some(handle) = handle_request {
                *handle = 0;
            }
            let state = Arc::clone(&self.state);
            let range = if range.is_empty() { None } else { Some(range.to_string()) };
            let mut task = StartStream::new(state, doc_url, range);
            post_delayed_task(ThreadId::UI, Some(&mut task), 0);
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            let Ok(st) = self.state.lock() else { return };
            if let Some(response) = response {
                response.set_status(st.status);
                response.set_mime_type(Some(&CefString::from(st.mime.as_str())));
                response.set_header_by_name(
                    Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")),
                    1,
                );
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                if let Some(total) = st.total {
                    let total = total.to_string();
                    response.set_header_by_name(
                        Some(&CefString::from("X-Skiff-Total")),
                        Some(&CefString::from(total.as_str())),
                        1,
                    );
                }
            }
            if let Some(length) = response_length {
                *length = st.content_length;
            }
        }

        #[allow(unsafe_code)]
        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: i32,
            bytes_read: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> i32 {
            let Ok(mut st) = self.state.lock() else { return 0 };
            let wanted = bytes_to_read.max(0) as usize;
            let pos = st.pos as usize;
            if pos >= st.data.len() {
                if let Some(read) = bytes_read {
                    *read = if st.status >= 400 { -2 } else { 0 };
                }
                return 0;
            }
            let count = wanted.min(st.data.len() - pos);
            // SAFETY: CEF hands us a buffer of `bytes_to_read` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(st.data[pos..pos + count].as_ptr(), data_out, count);
            }
            st.pos += count as u64;
            if let Some(read) = bytes_read {
                *read = count as i32;
            }
            i32::from(count > 0)
        }

        fn cancel(&self) {
            if let Ok(mut st) = self.state.lock() {
                st.cancelled = true;
                st.open_cb = None;
                st.data.clear();
            }
        }
    }
}

fn stream_resource(doc: Arc<Doc>, range: Option<(u64, u64)>) -> ResourceHandler {
    let state = Arc::new(Mutex::new(StreamState {
        data: Vec::new(),
        status: 200,
        mime: doc.kind.mime().to_string(),
        total: None,
        content_length: -1,
        overflow: false,
        done: false,
        cancelled: false,
        open_cb: None,
        pos: 0,
        doc_url: doc.url.clone(),
        range,
    }));
    StreamHandler::new(state)
}
/// A resource with in-memory bytes; `file` is `Some((file, total_len))` for a disk-backed body
/// (Range is applied in `open`).
fn resource(
    status: i32,
    mime: &str,
    charset: bool,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
    file: Option<(std::sync::Arc<std::fs::File>, u64)>,
) -> ResourceHandler {
    ReaderResource::new(std::sync::Arc::new(ReaderBody::new(
        status,
        mime.to_string(),
        charset,
        body,
        headers,
        file,
    )))
}

fn resource_lifetime(
    status: i32,
    mime: &str,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
) -> ResourceHandler {
    resource(status, mime, false, body, headers, None)
}

enum Content {
    Bytes(Vec<u8>),
    File(std::sync::Arc<std::fs::File>),
}

impl Clone for Content {
    fn clone(&self) -> Self {
        match self {
            Content::Bytes(bytes) => Content::Bytes(bytes.clone()),
            Content::File(file) => Content::File(std::sync::Arc::clone(file)),
        }
    }
}

struct ReaderBody {
    status: std::sync::atomic::AtomicI32,
    mime: String,
    charset: bool,
    headers: Vec<(String, String)>,
    /// Resolved slice of bytes: either an in-memory body or a file + offset/length.
    content: Mutex<Option<Content>>,
    /// Range request info (`start`, `len`) computed in `open`; `0` means whole body.
    range: Mutex<Option<(u64, u64)>>,
    /// Whole-body length (for Content-Length).
    total: u64,
    /// Range is supported when the response has `Accept-Ranges`.
    ranged: bool,
    offset: std::sync::atomic::AtomicU64,
}

impl ReaderBody {
    fn new(
        status: i32,
        mime: String,
        charset: bool,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
        file: Option<(std::sync::Arc<std::fs::File>, u64)>,
    ) -> Self {
        let (content, total, ranged) = match file {
            Some((file, total)) => (Some(Content::File(file)), total, true),
            None => {
                let len = body.len() as u64;
                (Some(Content::Bytes(body)), len, false)
            }
        };
        Self {
            status: std::sync::atomic::AtomicI32::new(status),
            mime,
            charset,
            headers,
            content: Mutex::new(content),
            range: Mutex::new(None),
            total,
            ranged,
            offset: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn apply_range(&self, request: Option<&mut Request>) {
        if !self.ranged {
            return;
        }
        let Some(request) = request else { return };
        let raw = request.header_by_name(Some(&CefString::from("range")));
        let header = ipc::userfree_to_string(&raw);
        let Some(spec) = header.trim().strip_prefix("bytes=") else {
            return;
        };
        let Some(first) = spec.split(',').next() else {
            return;
        };
        let mut parts = first.splitn(2, '-');
        let start_text = parts.next().unwrap_or("").trim();
        let end_text = parts.next().unwrap_or("").trim();
        let start = if start_text.is_empty() {
            // Suffix range: last N bytes.
            let Ok(n) = end_text.parse::<u64>() else {
                return;
            };
            self.total.saturating_sub(n)
        } else {
            let Ok(n) = start_text.parse::<u64>() else {
                return;
            };
            n
        };
        if start >= self.total {
            self.status.store(416, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut range) = self.range.lock() {
                *range = Some((start, 0));
            }
            return;
        }
        let end = if let Ok(n) = end_text.parse::<u64>() {
            n.min(self.total - 1)
        } else {
            self.total - 1
        };
        if end < start {
            return;
        }
        self.status.store(206, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut range) = self.range.lock() {
            *range = Some((start, end - start + 1));
        }
    }

    fn range_len(&self) -> (u64, u64) {
        let range = self.range.lock().ok().and_then(|r| *r);
        match range {
            Some((start, len)) => (start, len),
            None => (0, self.total),
        }
    }
}

wrap_resource_handler! {
    struct ReaderResource {
        body: std::sync::Arc<ReaderBody>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
            self.body.apply_range(request);
            if let Some(handle) = handle_request {
                *handle = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            let (start, len) = self.body.range_len();
            if let Some(response) = response {
                let status = self.body.status.load(std::sync::atomic::Ordering::Relaxed);
                response.set_status(status);
                response.set_mime_type(Some(&CefString::from(self.body.mime.as_str())));
                if self.body.charset {
                    response.set_charset(Some(&CefString::from("utf-8")));
                }
                for (name, value) in &self.body.headers {
                    response.set_header_by_name(
                        Some(&CefString::from(name.as_str())),
                        Some(&CefString::from(value.as_str())),
                        1,
                    );
                }
                if self.body.ranged && status == 206 {
                    let total = self.body.total;
                    let end = start + len.saturating_sub(1);
                    response.set_header_by_name(
                        Some(&CefString::from("Content-Range")),
                        Some(&CefString::from(format!("bytes {start}-{end}/{total}").as_str())),
                        1,
                    );
                }
            }
            if let Some(length) = response_length {
                *length = len as i64;
            }
        }

        #[allow(unsafe_code)]
        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: i32,
            bytes_read: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> i32 {
            let (range_start, range_len) = self.body.range_len();
            let wanted = bytes_to_read.max(0) as u64;
            let pos = self.body.offset.load(std::sync::atomic::Ordering::Relaxed);
            if pos >= range_len {
                if let Some(read) = bytes_read {
                    *read = 0;
                }
                return 0;
            }
            let want = wanted.min(range_len - pos);
            let content = self.body.content.lock().ok().and_then(|c| c.clone());
            let count = match content {
                Some(Content::Bytes(bytes)) => {
                    let start = (range_start + pos) as usize;
                    let end = (start + want as usize).min(bytes.len());
                    if start >= end {
                        return 0;
                    }
                    // SAFETY: CEF hands us a buffer of `bytes_to_read` bytes.
                    unsafe {
                        std::ptr::copy_nonoverlapping(bytes[start..end].as_ptr(), data_out, end - start);
                    }
                    end - start
                }
                Some(Content::File(file)) => {
                    use std::os::unix::fs::FileExt;
                    let mut buf = vec![0u8; want as usize];
                    let mut done = 0usize;
                    while done < buf.len() {
                        match file.read_at(&mut buf[done..], range_start + pos + done as u64) {
                            Ok(0) => break,
                            Ok(n) => done += n,
                            Err(_) => break,
                        }
                    }
                    if done > 0 {
                        // SAFETY: CEF hands us a buffer of `bytes_to_read` bytes.
                        unsafe {
                            std::ptr::copy_nonoverlapping(buf.as_ptr(), data_out, done);
                        }
                    }
                    done
                }
                None => return 0,
            };
            self.body.offset.store(pos + count as u64, std::sync::atomic::Ordering::Relaxed);
            if let Some(read) = bytes_read {
                *read = count as i32;
            }
            i32::from(count > 0)
        }
    }
}
