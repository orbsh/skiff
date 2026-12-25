//! `skiff://feed/` — the feed page surface (ADR-0013).
//!
//! One feed is one page row. Opening it does not load the feed URL; the browser process loads
//! `skiff://feed/?page=<id>`, a two-column shell (entry list left, preview right) served from inside
//! this binary. Feed entries live in the store beside the source (`FeedContent`), not as page rows:
//! an entry becomes a child row only when the reader opens it in a page, which goes through the
//! ordinary `/tab_open` path with the feed page as opener.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cef::*;
use rust_embed::RustEmbed;

pub const HOST: &str = "feed";
pub const PREFIX: &str = "skiff://feed/";

#[derive(RustEmbed)]
#[folder = "../skiff-panel/ui/feed/"]
struct Assets;

/// The page id a `skiff://feed/?page=<id>` view names.
pub fn page_id_of_view(url: &str) -> Option<u64> {
    let rest = url
        .strip_prefix(PREFIX)
        .or_else(|| url.strip_prefix("skiff://feed"))?;
    let query = rest.split(['?', '#']).nth(1).unwrap_or("");
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("page="))?
        .parse::<u64>()
        .ok()
}

/// The view url for a feed source page id.
pub fn view_url(page_id: u64) -> String {
    format!("{PREFIX}?page={page_id}")
}

fn mime(path: &str) -> (&'static str, bool) {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => ("text/html", true),
        "js" => ("text/javascript", true),
        "css" => ("text/css", true),
        "svg" => ("image/svg+xml", true),
        _ => ("application/octet-stream", false),
    }
}

struct FeedBody {
    status: i32,
    mime: String,
    charset: bool,
    body: Vec<u8>,
    offset: AtomicUsize,
    csp: Option<String>,
}

fn make(
    status: i32,
    mime: String,
    charset: bool,
    body: Vec<u8>,
    csp: Option<String>,
) -> ResourceHandler {
    FeedResource::new(Arc::new(FeedBody {
        status,
        mime,
        charset,
        body,
        offset: AtomicUsize::new(0),
        csp,
    }))
}

/// Route a `skiff://feed/…` request. Called by the shared `skiff` factory after the host check.
pub fn create(url: &str) -> ResourceHandler {
    let rest = url
        .strip_prefix(PREFIX)
        .or_else(|| url.strip_prefix("skiff://feed"))
        .unwrap_or(url);
    let path = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches('/');
    let asset = if path.is_empty() { "index.html" } else { path };
    let Some(file) = Assets::get(asset) else {
        let body = format!(
            "<!doctype html><meta charset=utf-8><title>feed</title><p>not in the feed page: {asset}"
        );
        return make(404, "text/html".to_string(), true, body.into_bytes(), None);
    };
    let (mime, text) = mime(asset);
    let csp = if asset == "index.html" {
        Some(
            "default-src 'self' data: blob:; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https: http:; frame-src 'none'; connect-src 'none'"
                .to_string(),
        )
    } else {
        None
    };
    make(200, mime.to_string(), text, file.data.into_owned(), csp)
}

wrap_resource_handler! {
    struct FeedResource {
        body: Arc<FeedBody>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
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
            if let Some(response) = response {
                response.set_status(self.body.status);
                response.set_mime_type(Some(&CefString::from(self.body.mime.as_str())));
                if self.body.charset {
                    response.set_charset(Some(&CefString::from("utf-8")));
                }
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                response.set_header_by_name(
                    Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")),
                    1,
                );
                if let Some(csp) = &self.body.csp {
                    response.set_header_by_name(
                        Some(&CefString::from("Content-Security-Policy")),
                        Some(&CefString::from(csp.as_str())),
                        1,
                    );
                }
            }
            if let Some(length) = response_length {
                *length = self.body.body.len() as i64;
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
            let start = self.body.offset.load(Ordering::Relaxed);
            let wanted = bytes_to_read.max(0) as usize;
            let end = (start + wanted).min(self.body.body.len());
            let count = end - start;
            if count > 0 {
                // SAFETY: CEF hands over a buffer of `bytes_to_read` bytes for us to fill.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.body.body[start..end].as_ptr(),
                        data_out,
                        count,
                    );
                }
                self.body.offset.store(end, Ordering::Relaxed);
            }
            if let Some(read) = bytes_read {
                *read = count as i32;
            }
            i32::from(count > 0)
        }
    }
}
