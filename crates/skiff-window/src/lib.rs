//! The window layer: CEF's object graph, its handlers, and the windows skiffd owns.
//!
//! Three entry points, three roles, one binary:
//!
//! - [`execute`] diverts CEF's own subprocesses (`--type=renderer`, `gpu-process`, …) at the very top
//!   of `main`. CEF re-executes this binary for each child, and every child must leave through here
//!   before the daemon opens a store or binds a socket.
//! - [`host`] runs the **browser process**: one profile, and windows made on request over a control
//!   socket ([`host`] the module) rather than one process per window. This is the only role that owns
//!   more than one window, and the only one that keeps cookies between windows.
//! - [`boot`] builds `Settings` (paths inside the distribution the sys crate downloaded, a cache
//!   directory, no sandbox in a dev build) and enters the message loop; [`collect`] and [`batch`] use it
//!   with no window at all.
//!
//! Two things about this cef-rs release shape all of the above, both measured rather than assumed:
//!
//! - **The command line is ours, not `cef::args::Args`'s.** CEF's switches have to be appended before
//!   `execute_process`, and a child is this binary re-executed, so the arguments CEF sees are the ones
//!   we build here.
//! - **The `App` object only works once `cef_api_version()` has an answer.** Since CEF 133 libcef asks the
//!   client which API version it was built against; Windows/macOS answer from `libcef_dll_wrapper`, Linux
//!   does not build that wrapper, and libcef's fallback answers -1 — which turns every object handed to
//!   it into `FATAL … called with invalid version -1`. `skiffd` supplies the answer (its
//!   `src/api_version.c`), which is what makes the app — and with it custom scheme registration — usable.
//!
//! The window itself is a CEF Views window (`window_create_top_level` + `browser_view_create`), so no
//! windowing crate sits in front of CEF: the frame is CEF's, `is_frameless` removes the chrome, and the
//! X11 handle it creates under XWayland is the same handle the WM tiles. See [`app`].

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]

use std::ffi::CString;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

use cef::*;

/// One enabled proxy rule as the browser receives it: a host rule (`*`/empty = all, suffix like
/// `example.com`, or `/regex/`) and the proxy address that serves that host.
#[derive(Clone, Debug)]
pub struct ProxyRule {
    pub domain: String,
    pub proxy: String,
}

#[derive(Clone, Debug, Default)]
struct ProxyState {
    /// Legacy single `browserProxy` setting; used only when no proxy rules exist.
    fallback: Option<String>,
    rules: Vec<ProxyRule>,
}

/// The configured proxy state for the next preference write. Empty/`none`/`off` = direct.
static PROXY: std::sync::Mutex<ProxyState> = std::sync::Mutex::new(ProxyState {
    fallback: None,
    rules: Vec::new(),
});

fn normalize_proxy(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|p| !p.is_empty() && !matches!(*p, "none" | "off"))
        .map(str::to_string)
}

/// Set the fallback proxy before CEF boots (or when a `/config_changed` carries only `browserProxy`).
pub fn set_proxy(proxy: Option<&str>) {
    PROXY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .fallback = normalize_proxy(proxy);
}

/// Set the rule list before CEF boots; the daemon only sends enabled rules.
pub fn set_proxy_rules(rules: Vec<(String, String)>) {
    let mut out = Vec::new();
    for (domain, proxy) in rules {
        if let Some(proxy) = normalize_proxy(Some(&proxy)) {
            out.push(ProxyRule {
                domain: domain.trim().to_string(),
                proxy,
            });
        }
    }
    PROXY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .rules = out;
}

/// Apply a config change: replace the fallback and rules, then write the `proxy` preference on the
/// global request context. Newly opened pages/navigations use the new routing without a restart.
pub fn set_proxy_config(proxy: Option<&str>, rules: Vec<(String, String)>) {
    set_proxy_rules(rules);
    set_proxy(proxy);
    apply_proxy_settings();
}

/// Write the stored proxy state to CEF's global request context (called at boot and on changes).
pub fn apply_proxy_settings() {
    let state = PROXY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let Some(context) = request_context_get_global_context() else {
        return;
    };
    apply_proxy_pref(&context, &state);
}

/// Kept for callers that only change the single `browserProxy` value.
pub fn apply_proxy(proxy: Option<&str>) {
    set_proxy(proxy);
    apply_proxy_settings();
}

fn js_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// PAC return value for a configured proxy address: `PROXY host:port`, or `SOCKS5 host:port` for
/// `socks5://…`/`socks://…`; a leading `http://`/`https://` is dropped (PAC's default scheme is HTTP).
fn pac_proxy_value(raw: &str) -> Option<String> {
    let proxy = raw.trim();
    if proxy.is_empty() || matches!(proxy, "none" | "off") {
        return None;
    }
    if let Some((scheme, rest)) = proxy.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        let rest = rest.trim_end_matches('/');
        if rest.is_empty() {
            return None;
        }
        let keyword = match scheme.as_str() {
            "socks5" | "socks" => "SOCKS5",
            "socks4" => "SOCKS4",
            "http" | "https" => "PROXY",
            other => return Some(format!("{} {}", other.to_ascii_uppercase(), rest)),
        };
        return Some(format!("{keyword} {rest}"));
    }
    Some(format!("PROXY {proxy}"))
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn rule_rank(domain: &str) -> i64 {
    let d = domain.trim();
    if d.is_empty() || d == "*" {
        0
    } else if d.len() >= 2 && d.starts_with('/') && d.ends_with('/') {
        1000
    } else {
        2000 + d.trim_start_matches('.').len() as i64
    }
}

fn build_pac(rules: &[ProxyRule]) -> String {
    let mut sorted: Vec<&ProxyRule> = rules.iter().collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(rule_rank(&r.domain)));
    let mut script = String::from(
        "function FindProxyForURL(url, host) {\n  host = (host || \"\").toLowerCase();\n",
    );
    let mut wildcard: Option<String> = None;
    for rule in sorted {
        let Some(value) = pac_proxy_value(&rule.proxy) else {
            continue;
        };
        let domain = rule.domain.trim();
        if domain.is_empty() || domain == "*" {
            if wildcard.is_none() {
                wildcard = Some(value);
            }
            continue;
        }
        if domain.len() >= 2 && domain.starts_with('/') && domain.ends_with('/') {
            let pattern = &domain[1..domain.len() - 1];
            script.push_str(&format!(
                "  if (new RegExp({}).test(host)) return {};\n",
                js_quote(pattern),
                js_quote(&value)
            ));
            continue;
        }
        let suffix = domain.trim_start_matches('.').to_ascii_lowercase();
        let dotted = format!(".{suffix}");
        script.push_str(&format!(
            "  if (host === {} || (host.length > {} && host.slice(host.length - {}) === {})) return {};\n",
            js_quote(&suffix),
            dotted.len(),
            dotted.len(),
            js_quote(&dotted),
            js_quote(&value)
        ));
    }
    if let Some(value) = wildcard {
        script.push_str(&format!("  return {};\n", js_quote(&value)));
    } else {
        script.push_str("  return \"DIRECT\";\n");
    }
    script.push_str("}\n");
    script
}

fn apply_proxy_pref(context: &cef::RequestContext, state: &ProxyState) {
    use cef::{ImplDictionaryValue, ImplPreferenceManager, ImplValue};
    let Some(mut dict) = cef::dictionary_value_create() else {
        return;
    };
    let mut mode = "direct";
    let mut server = None;
    let mut pac = None;
    if !state.rules.is_empty() {
        // Build a PAC only when at least one rule has a usable proxy; otherwise stay direct.
        let usable: Vec<ProxyRule> = state
            .rules
            .iter()
            .filter(|r| pac_proxy_value(&r.proxy).is_some())
            .cloned()
            .collect();
        if usable.is_empty() {
            mode = "direct";
        } else {
            mode = "pac_script";
            let script = build_pac(&usable);
            let encoded = base64(script.as_bytes());
            pac = Some(format!(
                "data:application/x-ns-proxy-autoconfig;base64,{encoded}"
            ));
        }
    } else if let Some(proxy) = state.fallback.as_ref() {
        mode = "fixed_servers";
        server = Some(if proxy.contains("://") {
            proxy.clone()
        } else {
            format!("http://{proxy}")
        });
    }
    dict.set_string(Some(&CefString::from("mode")), Some(&CefString::from(mode)));
    if let Some(server) = server {
        dict.set_string(
            Some(&CefString::from("server")),
            Some(&CefString::from(server.as_str())),
        );
    }
    if let Some(pac) = pac {
        dict.set_string(
            Some(&CefString::from("pac_url")),
            Some(&CefString::from(pac.as_str())),
        );
    }
    let Some(mut value) = value_create() else {
        return;
    };
    let set_ok = value.set_dictionary(Some(&mut dict));
    let name = CefString::from("proxy");
    let mut error = CefString::from("init");
    let ok = context.set_preference(Some(&name), Some(&mut value), Some(&mut error));
    if ok == 0 || set_ok == 0 {
        eprintln!("[proxy] preference update failed (set={set_ok}): {error}");
    }
}

/// `argv` handed to CEF, with the switches this process needs.
///
/// The strings are kept alive in the same struct as the pointer array that points at them: CEF keeps
/// the pointer for the life of the process, so dropping either half early is a use-after-free that
/// would show up as a garbled switch much later.
pub(crate) struct MainArgs {
    _strings: Vec<CString>,
    _pointers: Vec<*mut c_char>,
    main: cef::MainArgs,
}

impl MainArgs {
    pub(crate) fn new() -> Self {
        let strings: Vec<CString> = std::env::args()
            .map(|a| CString::new(a).unwrap_or_default())
            .collect();
        // No Ozone switch on purpose: CEF takes an X11 window handle on Linux, so under a Wayland
        // compositor we go through XWayland (niri provides `DISPLAY=:0`). Forcing
        // `--ozone-platform=wayland` would leave nothing to hand CEF.
        // CEF switches a caller wants appended go here — children inherit them, because a child is
        // this binary re-executed with its own `--type=…`.
        //
        // No `--proxy-server` switch: that is a command-line preference and locks it read-only. The
        // proxy lives on the dedicated request context's `proxy` preference instead.
        let mut pointers: Vec<*mut c_char> =
            strings.iter().map(|s| s.as_ptr().cast_mut()).collect();
        let main = cef::MainArgs {
            argc: pointers.len() as i32,
            argv: pointers.as_mut_ptr(),
        };
        Self {
            _strings: strings,
            _pointers: pointers,
            main,
        }
    }

    pub(crate) fn as_ref(&self) -> &cef::MainArgs {
        &self.main
    }
}

/// CEF's own convention: `execute_process` returns -1 in the process that must continue as the
/// browser process, and anything else is a subprocess's exit code, which `main` returns verbatim.
pub fn execute() -> Option<i32> {
    let args = MainArgs::new();
    let mut app = app::app();
    let code = cef::execute_process(Some(args.as_ref()), Some(&mut app), std::ptr::null_mut());
    if code == -1 { None } else { Some(code) }
}

/// Where the distribution lives: `$CEF_PATH/<version>/cef_linux_x86_64`, the layout `cef-dll-sys`
/// downloads into. Found by looking at what is there instead of hard-coding a version: the version
/// belongs to the crate and moves with it.
pub(crate) fn dist_dir() -> Result<PathBuf, String> {
    let root = std::env::var_os("CEF_PATH")
        .map(PathBuf::from)
        .ok_or("CEF_PATH is not set: no CEF distribution to boot from")?;
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    let newest = versions
        .pop()
        .ok_or_else(|| format!("{} holds no CEF version", root.display()))?;
    for candidate in [
        "cef_linux_x86_64",
        "cef_linux_arm64",
        "cef_macos_x86_64",
        "cef_windows_x86_64",
    ] {
        let dir = newest.join(candidate);
        if dir.join("libcef.so").exists() || dir.join("libcef.dll").exists() {
            return Ok(dir);
        }
    }
    Err(format!(
        "{} holds no usable CEF distribution",
        newest.display()
    ))
}

pub(crate) fn cef_path(p: &Path) -> cef::CefString {
    cef::CefString::from(p.to_string_lossy().as_ref())
}

/// Boot CEF and run its message loop. Returns when the loop ends (the last window closed).
pub fn boot(cache_dir: &Path) -> Result<(), String> {
    boot_with(cache_dir, false)
}

/// Boot CEF with windowless rendering allowed, and run its message loop until the collector is done.
///
/// `windowless_rendering_enabled` is process-wide by CEF's design (a browser is windowless because its
/// `WindowInfo` says so, not because the process does), so this is only needed before a hidden browser
/// exists — which is exactly the collect path (ADR-0007).
pub fn boot_windowless(cache_dir: &Path) -> Result<(), String> {
    boot_with(cache_dir, true)
}

/// The `cef::Settings` this process boots with, as a value rather than as statements inside `boot_with`.
///
/// It is a separate function so that "what do we actually hand CEF" has an answer that is not a careful
/// reading of the boot path: [`settings_report`] prints it and `tests/settings.rs` asserts on it, both
/// without a display and without initialising CEF.
///
/// **CEF has no font or encoding setting here.** `cef_settings_t` is paths, locale, logging and process
/// flags; the font fields the task of "pages render differently" usually means (`default_font_size`,
/// `minimum_logical_font_size`, `default_encoding`, `remote_fonts`, `javascript`) live on
/// `CefBrowserSettings` — see [`app::paper_settings`]. Nothing below reaches text.
pub fn cef_settings(dist: &Path, exe: &Path, cache_dir: &Path, windowless: bool) -> cef::Settings {
    // A dev build runs without CEF's setuid sandbox; the packaged build gets it back (PLAN P5).
    // Everything else is CEF's own default, and CEF's own default is *zero*: `CefStructBase::Init`
    // memsets the struct before `size` is set (`include/internal/cef_types_wrappers.h`), so
    // `Settings::default()` in this binding is byte-identical to a C++ `CefSettings` on the stack.
    cef::Settings {
        no_sandbox: 1,
        browser_subprocess_path: cef_path(exe),
        resources_dir_path: cef_path(dist),
        locales_dir_path: cef_path(&dist.join("locales")),
        root_cache_path: cef_path(cache_dir),
        log_severity: cef::LogSeverity::ERROR,
        log_file: cef_path(&cache_dir.join("cef.log")),
        // Needed only so a *windowless* browser may be created; visible windows keep rendering natively.
        windowless_rendering_enabled: i32::from(windowless),
        ..Default::default()
    }
}

/// What skiff hands CEF, in words — printed by `skiffd`'s settings probe and by `tests/settings.rs`.
///
/// Every number here was measured on this machine, not assumed: a page that reports
/// `getComputedStyle(body).fontSize`, the computed size of `<pre>`, and `canvas.measureText` widths for
/// `16px sans-serif|serif|monospace` returns *identical* values in a skiff collector and in stock
/// Chromium's headless renderer at the same dpr (16px, 13px, 410.03 / 376.38 / 518.40 px for the
/// pangram). That is why the zeroed font fields below are left alone rather than "restored" to 16/13:
/// zero *is* stock, and writing 16 would be inventing a default CEF does not have.
pub fn settings_report(dist: &Path, exe: &Path, cache: &Path, windowless: bool) -> String {
    let s = cef_settings(dist, exe, cache, windowless);
    let b = app::paper_settings();
    format!(
        "\
CEF (cef::Settings) — nothing here reaches text
  no_sandbox                  {no_sandbox}
  browser_subprocess_path     {subprocess}
  resources_dir_path          {resources}
  locales_dir_path            {locales}
  root_cache_path             {root}
  log_severity                {sev:?}
  log_file                    {log}
  windowless_rendering_enabled {windowless}
  command_line_args_disabled  {args_disabled}   (0 = switches allowed; the only one added is --proxy-server)
  locale                      '{locale}'   (empty = the system's, reported to pages as navigator.language)
  accept_language_list        '{accept}'   (empty = derived from the locale)

browser (cef::BrowserSettings) — handed to every page, window or off-screen
  standard/fixed/serif/sans-serif/cursive/fantasy font family  (all empty: libcef picks)
    measured: sans-serif → Liberation Sans, serif → Liberation Serif, monospace → Noto Sans Mono,
              CJK/JP fallback identical to stock Chromium (a 15-char CJK string is 240px at 16px)
  default_font_size           {font_size}   (0 = libcef's default, measured 16px)
  default_fixed_font_size     {fixed_size}   (0 = libcef's default, measured 13px)
  minimum_font_size           {min_size}   (0 = libcef's default)
  minimum_logical_font_size   {min_logical}   (0 = libcef's default, libcef fills in 6)
  default_encoding            '{encoding}'   (empty = ISO-8859-1)
  remote_fonts/javascript/…   {states}   (0 = STATE_DEFAULT: libcef's answer, not ours)
  background_color            0x{background:08X}   (paper, not ink: the binding zeroes what C++ leaves 0 too)
  windowless_frame_rate       {frame_rate}   (0 for a native window, 30 off-screen: 0 would be clamped to 1)
",
        no_sandbox = s.no_sandbox,
        subprocess = s.browser_subprocess_path,
        resources = s.resources_dir_path,
        locales = s.locales_dir_path,
        root = s.root_cache_path,
        sev = s.log_severity,
        log = s.log_file,
        windowless = s.windowless_rendering_enabled,
        args_disabled = s.command_line_args_disabled,
        locale = s.locale,
        accept = s.accept_language_list,
        font_size = b.default_font_size,
        fixed_size = b.default_fixed_font_size,
        min_size = b.minimum_font_size,
        min_logical = b.minimum_logical_font_size,
        encoding = b.default_encoding,
        states = STATE_DEFAULT_AS_WE_PASS,
        background = b.background_color,
        frame_rate = b.windowless_frame_rate,
    )
}

/// The state fields we pass, spelled out: `0` is `STATE_DEFAULT`, i.e. "libcef decides".
const STATE_DEFAULT_AS_WE_PASS: i32 = 0;

fn boot_with(cache_dir: &Path, windowless: bool) -> Result<(), String> {
    let dist = dist_dir()?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("{}: {e}", cache_dir.display()))?;

    let settings = cef_settings(&dist, &exe, cache_dir, windowless);

    let args = MainArgs::new();
    let mut app = app::app();
    trace("cef initialize: calling");
    let code = cef::initialize(
        Some(args.as_ref()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if code != 1 {
        return Err(format!("cef_initialize returned {code}"));
    }
    trace("cef initialize: done, message loop");
    cef::run_message_loop();
    cef::shutdown();
    Ok(())
}

mod adblock;
pub mod app;
/// The daemon is not there any more: report it and end the message loop (see [`app::gone`]).
pub use app::{NavVerdict, gone, lost, set_adblock_rules, set_keybindings, set_navigation_gate};

/// Install the short-budget daemon dispatcher used by synchronous browser-side calls (see
/// `ipc::set_fast_invoke`). A page's async requests keep the full budget.
pub fn set_fast_invoke(dispatcher: std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>) {
    ipc::set_fast_invoke(dispatcher);
}
mod batch;
mod collect;
mod feed;
pub mod host;
mod ipc;
mod panel;
mod reader;

/// Render one page off-screen and write a thumbnail. Prints a JSON line: title, dominant colour, path.
///
/// No window is created, nothing takes focus, and the render shares this process's session — which is
/// the whole point (ADR-0007).
/// Export a list of urls as markdown, one browser per page, no window (ADR-0008's batch half).
///
/// `dispatcher` is the same verb handler a window uses: the page's `/export_md` and `/extract_for`
/// travel the ordinary channel, so the batch writes files with the same code a hand-made export does.
pub fn batch(
    cache_dir: &Path,
    urls: Vec<String>,
    dispatcher: Box<dyn Fn(&str) -> String>,
    inline: bool,
) -> Result<String, String> {
    // The queue learns that a page is finished from the verb that wrote its file — the only signal that
    // says "this one is done" rather than "this one has been asked".
    let dispatcher = Box::new(move |request: &str| {
        let answer = dispatcher(request);
        if request.contains("\"/export_md\"") && answer.contains("\"ok\":true") {
            batch::note_export(&answer);
        }
        answer
    });
    ipc::set_invoke(dispatcher);
    batch::run(cache_dir, urls, inline)
}

pub fn collect(cache_dir: &Path, url: &str, out: &Path, scripts: bool) -> Result<String, String> {
    let url = reader::capture_url(url);
    collect::run(cache_dir, &url, out, scripts)
}

/// Whether `url` is a document skiff has a reader for (`.pdf` / `.epub` / `.md`).
pub fn is_document_url(url: &str) -> bool {
    reader::is_document_url(url)
}

/// The url a tab should load for `url`: `skiff://reader/?doc=<id>` for a document, else `url`.
pub fn document_view_url(url: &str) -> String {
    reader::open_url(url)
}

/// The document url a `skiff://reader/?doc=<id>` view names, when it is a reader view.
pub fn document_url_of_view(url: &str) -> Option<String> {
    reader::document_url_of_reader(url)
}

/// When this process started, for [`trace`].
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Milliseconds since this process started, printed when `SKIFF_TRACE` is set. Startup is a number, not a
/// feeling: the launcher's "3 seconds" has to be attributable before anything is changed for it.
pub fn trace(what: &str) {
    if std::env::var_os("SKIFF_TRACE").is_none() {
        return;
    }
    let start = START.get_or_init(std::time::Instant::now);
    eprintln!("[{:>5}ms] {what}", start.elapsed().as_millis());
}

/// Run the **browser process**: one CEF process, one profile, every window.
///
/// This is the role `skiffd window` used to take on per window. It boots CEF with `cache_dir` as its only
/// profile and then serves `control` — windows arrive as `/window_open` requests (`crate::host`) from
/// `skiffd window`, from a page's `Alt+s`, and from the daemon's `/reopen`. The message loop ends with
/// the last window, which is also how the process ends.
///
/// `dispatcher` is the daemon's verb surface over the socket, and `registry` is how each window registers
/// with it: nothing about the store is here. A window's page rows, titles and unregisters travel to the
/// daemon exactly as they did when one process held one window.
pub fn host(
    cache_dir: &Path,
    control: &Path,
    dispatcher: std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>,
    registry: std::sync::Arc<dyn Registry>,
) -> Result<(), String> {
    // An export reaches the verbs twice in a process lifetime: a visible tab pressing `m`, and a
    // hidden browser in `/osr_batch`. The batch queue learns "this page is done" from the answer to
    // `/export_md`, so the browser process's channel needs the same note as `batch()` installs.
    let dispatcher: std::sync::Arc<dyn Fn(&str) -> String + Send + Sync> =
        std::sync::Arc::new(move |request: &str| {
            let answer = dispatcher(request);
            if request.contains("\"/export_md\"") && answer.contains("\"ok\":true") {
                batch::note_export(&answer);
            }
            answer
        });
    ipc::set_async_invoke(std::sync::Arc::clone(&dispatcher));
    ipc::set_invoke(Box::new(move |request: &str| dispatcher(request)));
    // The inventory the windows register with. Installed before CEF starts, because the first window
    // registers the moment it is created.
    app::attach_registry(registry);
    // Ad filters are read from the daemon once, before the first page can request anything; the
    // daemon pushes `/adblock_changed` afterwards. Fail-open when the daemon is unreachable.
    app::load_adblock();
    // Before `initialize`: the listener starts at `on_context_initialized`, the first moment a request
    // could make a browser.
    host::listen_at(control);
    // The browser process may also run hidden windowless browsers for captures: one process means
    // one profile, so background captures see the windows' session instead of a cold cookie jar.
    boot_windowless(cache_dir)
}

/// How a request line reaches one window. The daemon's sink writes it down a socket; a window process
/// that holds its own store posts it to CEF's UI thread. `Err` means the window is gone.
pub type Sink = std::sync::Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Install the compositor's window-raise implementation (the daemon calls this before CEF boots).
pub fn attach_desktop(desktop: std::sync::Arc<dyn Desktop>) {
    app::attach_desktop(desktop);
}

/// What a window must be able to tell the side that routes clicks, and what that side must be able to
/// ask of the window.
///
/// It is a trait rather than a struct because the two ends live in different crates and, in the end, in
/// different processes: `skiffd::windows::Inventory` implements it for the daemon's own registration
/// table today, and the same three calls are what a window would send down its socket to a daemon in
/// another process. Nothing in `app` knows which of the two it is talking to.
pub trait Registry: Send + Sync {
    /// Add a window; the returned id is what frames name.
    fn register(&self, pid: u32, sink: Sink) -> String;
    /// Replace what this window holds: its pages, whether it has a console tab, its instance
    /// number (`0` = main, `N` = sidecar N), and its active page id (`0` = none yet). `false` means
    /// it is no longer registered.
    fn update(
        &self,
        id: &str,
        pages: Vec<(u64, String)>,
        console: bool,
        instance: u32,
        active_page: u64,
    ) -> bool;
    /// Forget a window (it is closing).
    fn unregister(&self, id: &str) -> bool;
}

/// What the desktop provides beside the window: raising one, and the clipboard.
///
/// CEF's own `activate`/`bring_to_top` covers X11, macOS and Windows, but a Wayland compositor has
/// no global activation and needs its own call (niri's `focus-window`); the browser process asks
/// this seam after CEF, with the window's title and pid. The daemon installs an implementation, and
/// a build without one is a no-op for raising.
///
/// The clipboard is here for the same reason — it is an OS service, not a page capability. A page
/// has no reliable way to write it from a browser-process keypress: `navigator.clipboard` wants an
/// activation the keypress never grants, `execCommand('copy')` refuses unfocused or hidden
/// documents, and a strict-CSP page may refuse the injected script altogether.
pub trait Desktop: Send + Sync {
    fn raise(&self, title: &str, pid: u32);
    /// Write `text` to the system clipboard. `Err` means no text was written; the caller may fall
    /// back to the page-side copy path.
    fn clipboard(&self, _text: &str) -> Result<(), String> {
        Err("no clipboard backend".to_string())
    }
}

/// Whether this build carries the window layer at all. `skiffd` builds without CEF (store, config and
/// socket only); a build with `skiff-window` linked is the one that can open pages.
pub const LINKED: bool = true;
