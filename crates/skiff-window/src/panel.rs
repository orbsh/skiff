//! `skiff://panel/` — the console, served from inside the binary.
//!
//! The panel used to be a directory that mudrad served over HTTP on :9299 while the console talked to
//! it over a WebSocket on :9300. Two ports, one process, and a page whose origin had nothing to do with
//! skiff. Here the assets are compiled into `skiffd` (they are the static output of
//! `crates/skiff-panel/ui/build.sh`) and served through CEF's own scheme machinery, so the console's
//! origin *is* skiff, it loads with the browser process already running, and there is nothing to
//! start, watch or find a free port for.
//!
//! A custom scheme only reaches a handler if the app registered it as a scheme before `initialize`
//! (`on_register_custom_schemes` in `app.rs`); the handler comes after, once the context exists.

use cef::*;

/// The scheme name. `skiff://panel/…` is what the panel and the console URL both use.
pub const SCHEME: &str = "skiff";

#[derive(rust_embed::RustEmbed)]
#[folder = "../skiff-panel/dist/"]
#[exclude = "*.lock"]
struct Assets;

fn mime(path: &str) -> (&'static str, bool) {
    match path.rsplit('.').next() {
        Some("html") => ("text/html", true),
        Some("js") => ("text/javascript", true),
        Some("css") => ("text/css", true),
        Some("json") => ("application/json", true),
        Some("wasm") => ("application/wasm", false),
        Some("svg") => ("image/svg+xml", true),
        Some("png") => ("image/png", false),
        Some("ico") => ("image/x-icon", false),
        Some("woff2") => ("font/woff2", false),
        // Unknown suffix: serve bytes rather than guess at a MIME type.
        _ => ("application/octet-stream", false),
    }
}

/// `skiff://panel/a/b.css` → `a/b.css`; a bare origin means the document itself.
fn asset_path(url: &str) -> String {
    let path = url
        .strip_prefix("skiff://panel")
        .or_else(|| url.strip_prefix("skiff://"))
        .unwrap_or(url);
    let path = path.trim_start_matches('/');
    let path = path.split(['?', '#']).next().unwrap_or(path);
    if path.is_empty() {
        "index.html".to_string()
    } else {
        path.to_string()
    }
}

/// The factory skiffd hands CEF once the browser process is up.
pub fn factory() -> SchemeHandlerFactory {
    PanelFactory::new()
}

wrap_scheme_handler_factory! {
    struct PanelFactory;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let url = request.map(|r| crate::ipc::userfree_to_string(&r.url())).unwrap_or_default();
            // One `skiff` scheme, two hosts: `panel` is the console, `reader` is the document reader
            // (ADR-0012). Same-origin per host, so the reader's shell and document bytes share an
            // origin while the console keeps its own storage and styles.
            let host = url
                .trim_start_matches("skiff://")
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            if host == crate::reader::HOST {
                return Some(crate::reader::create(&url));
            }
            if host == crate::feed::HOST {
                return Some(crate::feed::create(&url));
            }
            let path = asset_path(&url);
            let Some(file) = Assets::get(&path) else {
                return Some(missing(&path));
            };
            let (mime, text) = mime(&path);
            Some(PanelResource::new(200, file.data.into_owned(), mime.to_string(), text, std::cell::Cell::new(0)))
        }
    }
}

fn missing(path: &str) -> ResourceHandler {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>not found</title>\
         <body style=\"background:#101418;color:#e8eef6;font:16px sans-serif;padding:48px\">\
         <h1 style=\"font-size:24px\">not in the panel</h1><p style=\"opacity:.7\">{path}</p>"
    );
    PanelResource::new(
        404,
        body.into_bytes(),
        "text/html".to_string(),
        true,
        std::cell::Cell::new(0),
    )
}

wrap_resource_handler! {
    struct PanelResource {
        status: i32,
        body: Vec<u8>,
        mime: String,
        charset: bool,
        // CEF reads a body in chunks and may clone the handler per read; the cursor has to be shared,
        // which is what makes this interior mutability rather than a field CEF can reset.
        offset: std::cell::Cell<usize>,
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
                response.set_status(self.status);
                response.set_mime_type(Some(&CefString::from(self.mime.as_str())));
                if self.charset {
                    response.set_charset(Some(&CefString::from("utf-8")));
                }
                // The panel's own fetches and module loads arrive with an Origin on a standard scheme;
                // without this they are refused before they reach the factory (measured: no request
                // for the script at all, only for the document and its stylesheet).
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                // The console's assets are embedded in the binary: a new build must be read fresh,
                // never answered from Chromium's disk cache after a browser restart.
                response.set_header_by_name(
                    Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")),
                    1,
                );
            }
            if let Some(length) = response_length {
                *length = self.body.len() as i64;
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
            let start = self.offset.get();
            let wanted = bytes_to_read.max(0) as usize;
            let end = (start + wanted).min(self.body.len());
            let count = end - start;
            if count > 0 {
                // SAFETY: CEF hands over a buffer of `bytes_to_read` bytes for us to fill.
                unsafe {
                    std::ptr::copy_nonoverlapping(self.body[start..end].as_ptr(), data_out, count);
                }
                self.offset.set(end);
            }
            if let Some(read) = bytes_read {
                *read = count as i32;
            }
            // 1 as long as this call produced bytes, 0 only once called past the end: CEF treats a
            // false with data in the same call as a failed response (measured — the whole body
            // arrived and the navigation still ended in ERR_FAILED).
            i32::from(count > 0)
        }
    }
}
