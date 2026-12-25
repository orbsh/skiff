//! A page rendered off-screen: the pixel half of the browser (ADR-0007).
//!
//! A native CEF window hands the browser process no pixels at all — `CefViewDelegate` has no paint
//! hook and 158.0.7's public headers expose no screenshot — so anything skiff wants to *look* at a
//! page (a thumbnail, a dominant colour) has to come from windowless rendering: a hidden browser in
//! this same process, whose `RenderHandler::on_paint` receives the composited RGBA buffer.
//!
//! Three properties make this the right shape rather than a second headless Chrome:
//!
//!   - it is one process, so the collector shares the running `RequestContext` and therefore the
//!     session: a page that needs a login is already logged in;
//!   - no window is created, so nothing appears and nothing takes focus;
//!   - the pixels are the real thing, not a CSS heuristic (the colour the rail guesses from
//!     `meta[theme-color]` is a hint; this is what the page looks like).
//!
//! The DOM does *not* need this path: `execute_java_script`/`get_source` work on any browser, visible
//! or not, so markdown extraction does not pay for a second render.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;

use cef::*;

/// What the collector was asked to do, and what it has so far. All of it is UI-thread state: every
/// callback below runs on CEF's UI thread, which is also the thread that entered the message loop.
/// Several jobs may be in flight at once — each one owns a hidden browser, its own client and its
/// own reply channel — so the callbacks carry the job id rather than reading one global slot.
struct Job {
    url: String,
    out: std::path::PathBuf,
    size: (i32, i32),
    /// Keep the page's chrome (hints, rail, scrollbar) — a preview of what a tab would draw.
    scripts: bool,
    /// The page row this capture belongs to (0 for a standalone `collect`); the hidden page sends
    /// its markdown back tagged with it so the daemon stores it under pages/<id>/.
    page_id: u64,
    /// The markdown extraction was asked for once (the load-end timer only fires once per load).
    md_sent: bool,
    browser: Option<Browser>,
    title: String,
    /// The last composited frame, RGBA, `size.0 * size.1 * 4` bytes.
    frame: Vec<u8>,
    /// The frame has been handed to an encoder thread; no more frames are copied.
    finalizing: bool,
    /// Empty-frame settle retries, so a slow first paint is not reported as "never painted".
    retries: u8,
    /// The settle step has been scheduled (the reader's painted signal or the fallback timer won).
    settle_armed: bool,
    /// Printed once, at the end.
    done: bool,
    /// The browser for this job has been created (or creation was refused).
    started: bool,
    /// The answer kept until the browser closes and the job is finalized.
    answer: Option<Result<String, String>>,
    /// A browser-process capture: the answer goes back over this channel on close and the message
    /// loop keeps running. A standalone `skiffd collect` has no reply and quits its loop instead.
    reply: Option<Sender<Result<String, String>>>,
}

thread_local! {
    static JOBS: RefCell<HashMap<u64, Job>> = RefCell::new(HashMap::new());
}

/// True in the long-lived browser process, where closing a collector browser must not end the
/// message loop; false in a standalone `skiffd collect`, whose loop ends with its one browser.
static EMBEDDED: AtomicBool = AtomicBool::new(false);
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// Ask for one off-screen render. Returns once the page has been captured (or failed), with the JSON
/// line the CLI prints.
pub fn run(
    cache_dir: &std::path::Path,
    url: &str,
    out: &std::path::Path,
    scripts: bool,
) -> Result<String, String> {
    let size = (1280, 900);
    EMBEDDED.store(false, Ordering::Relaxed);
    let job_id = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    JOBS.with(|jobs| {
        jobs.borrow_mut().insert(
            job_id,
            Job {
                url: url.to_string(),
                out: out.to_path_buf(),
                size,
                scripts,
                page_id: 0,
                md_sent: false,
                browser: None,
                title: String::new(),
                frame: Vec::new(),
                finalizing: false,
                retries: 0,
                settle_armed: false,
                done: false,
                started: false,
                answer: None,
                reply: None,
            },
        );
    });
    if let Err(why) = crate::boot_windowless(cache_dir) {
        JOBS.with(|jobs| jobs.borrow_mut().remove(&job_id));
        return Err(why);
    }
    // The loop has ended; whatever the collector wrote is the answer.
    let answer = RESULT.with(|slot| slot.borrow_mut().take());
    answer.unwrap_or_else(|| Err("the collector never produced an answer".to_string()))
}

thread_local! {
    /// The one JSON line the run ends with, set by `finalize` for a standalone run.
    static RESULT: RefCell<Option<Result<String, String>>> = const { RefCell::new(None) };
}

/// Called from `on_context_initialized` when a collector job is waiting: start the hidden browsers.
pub fn start() -> bool {
    let ids: Vec<u64> = JOBS.with(|jobs| {
        jobs.borrow()
            .iter()
            .filter(|(_, job)| !job.started && !job.done)
            .map(|(id, _)| *id)
            .collect()
    });
    for id in &ids {
        begin(*id);
    }
    !ids.is_empty()
}

/// A capture inside the running browser process — the profile/session is the one the windows use.
///
/// A separate `skiffd collect` process cannot share that profile (chromium's ProcessSingleton), so
/// asking the browser process to run a hidden windowless browser is the only way a saved link or a
/// hover thumbnail sees the cookies the reader already signed in with. Several captures may run at
/// once, each with its own hidden browser and job id.
pub fn embedded(
    url: &str,
    out: &std::path::Path,
    scripts: bool,
    page_id: u64,
) -> Result<String, String> {
    let url = crate::reader::capture_url(url);
    embedded_with_url(&url, out, scripts, page_id)
}

fn embedded_with_url(
    url: &str,
    out: &std::path::Path,
    scripts: bool,
    page_id: u64,
) -> Result<String, String> {
    EMBEDDED.store(true, Ordering::Relaxed);
    let (reply, answer) = std::sync::mpsc::channel();
    let mut task = StartEmbedded::new(url.to_string(), out.to_path_buf(), scripts, page_id, reply);
    post_delayed_task(ThreadId::UI, Some(&mut task), 0);
    answer
        .recv_timeout(std::time::Duration::from_millis(
            WATCHDOG_MS as u64 + SETTLE_MS as u64 + 5_000,
        ))
        .map_err(|_| "the browser process did not answer the capture request".to_string())?
}

wrap_task! {
    struct StartEmbedded {
        url: String,
        out: std::path::PathBuf,
        scripts: bool,
        page_id: u64,
        reply: Sender<Result<String, String>>,
    }

    impl Task {
        fn execute(&self) {
            let job_id = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
            JOBS.with(|jobs| {
                jobs.borrow_mut().insert(
                    job_id,
                    Job {
                        url: self.url.clone(),
                        out: self.out.clone(),
                        size: (1280, 900),
                        scripts: self.scripts,
                        page_id: self.page_id,
                        md_sent: false,
                        browser: None,
                        title: String::new(),
                        frame: Vec::new(),
                        finalizing: false,
                        retries: 0,
                        settle_armed: false,
                        done: false,
                        started: true,
                        answer: None,
                        reply: Some(self.reply.clone()),
                    },
                );
            });
            begin(job_id);
        }
    }
}

/// Start the hidden windowless browser for one job (the UI thread owns the map).
fn begin(job_id: u64) {
    let Some((url, scripts)) = JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        let job = jobs.get_mut(&job_id)?;
        if job.started && job.browser.is_some() {
            return None;
        }
        job.started = true;
        Some((job.url.clone(), job.scripts))
    }) else {
        return;
    };

    let mut window_info = WindowInfo::default();
    // Off-screen: no parent handle, nothing to show. The global
    // `Settings::windowless_rendering_enabled` is already 1 (see `boot`), which is what CEF requires
    // before a windowless browser may exist.
    window_info = window_info.set_as_windowless(0);

    let mut client = ShotClient::new(job_id);
    let url = CefString::from(url.as_str());
    // One definition of a page's settings (`app::paper_settings`), plus the rate this one paints at:
    // 30 is CEF's documented default and 0 would be clamped to 1, i.e. a still frame cached from a
    // page that was still reflowing.
    let mut settings = crate::app::paper_settings();
    settings.windowless_frame_rate = 30;

    // A collector renders no chrome unless asked: the flag travels with the browser into its renderer
    // (a static in this process would never be seen there), and `--scripts` is how the rail and the
    // scrollbar get inspected without a window manager in the way.
    let mut extra_info = dictionary_value_create();
    if let Some(info) = extra_info.as_mut() {
        let key = CefString::from(crate::ipc::BARE_KEY);
        info.set_int(Some(&key), if scripts { 0 } else { 1 });
    }
    let created = browser_host_create_browser(
        Some(&window_info),
        Some(&mut client),
        Some(&url),
        Some(&settings),
        extra_info.as_mut(),
        None,
    );
    if created == 0 {
        finish(job_id, Err("browser_host_create_browser failed".into()));
    } else {
        // A page that never finishes loading must not hang the daemon.
        let mut watchdog = Watchdog::new(job_id);
        post_delayed_task(ThreadId::UI, Some(&mut watchdog), WATCHDOG_MS);
    }
}

/// How long a capture may take before the collector gives up on it.
const WATCHDOG_MS: i64 = 15_000;
/// How long to wait after `on_load_end` before reading the frame: fonts and lazy images land late.
const SETTLE_MS: i64 = 600;
/// Reader views render the first PDF page asynchronously after load-end. Reader shells that report
/// their own first paint (`/reader_painted`) settle on that signal instead; this stays as the
/// fallback for views that do not (PDF/EPUB) and for a shell that failed before signalling.
const SETTLE_READER_MS: i64 = 4_000;
/// Grace between the reader's painted signal and reading the frame, so the compositor has handed
/// over a frame that contains the content (windowless rendering is capped at 30 fps).
const SETTLE_PAINTED_MS: i64 = 150;

/// Arm the settle step once per job. Both the reader's painted signal and the fallback timer call
/// this; whichever arrives first wins and the other becomes a no-op.
fn arm_settle(job_id: u64, delay: i64) {
    let armed = JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        let Some(job) = jobs.get_mut(&job_id) else {
            return false;
        };
        if job.done || job.finalizing || job.settle_armed {
            return false;
        }
        job.settle_armed = true;
        true
    });
    if armed {
        let mut settle = Settle::new(job_id);
        post_delayed_task(ThreadId::UI, Some(&mut settle), delay);
    }
}

/// The reader shell (`skiff://reader/`) reporting that its first content is painted. Called from
/// the collector client when the page sends `/reader_painted`.
pub(crate) fn reader_painted(job_id: u64) {
    arm_settle(job_id, SETTLE_PAINTED_MS);
}

wrap_task! {
    struct SettleFallback {
        job: u64,
    }

    impl Task {
        fn execute(&self) {
            arm_settle(self.job, 0);
        }
    }
}

wrap_task! {
    struct Watchdog {
        job: u64,
    }

    impl Task {
        fn execute(&self) {
            // Only fires if nothing finished the job: a finished job posts no answer twice.
            let pending = JOBS.with(|jobs| {
                jobs.borrow().get(&self.job).is_some_and(|job| !job.done)
            });
            if pending {
                finish(self.job, Err("timed out waiting for the page".into()));
            }
        }
    }
}

wrap_task! {
    struct Settle {
        job: u64,
    }

    impl Task {
        fn execute(&self) {
            // Take the last composited frame and encode it off the UI thread. Encoding a 1280x900
            // frame (histogram + WebP) is real work; the windows must not wait for it.
            let (retry, work) = JOBS.with(|jobs| {
                let mut jobs = jobs.borrow_mut();
                let Some(job) = jobs.get_mut(&self.job) else {
                    return (false, None);
                };
                if job.done || job.finalizing {
                    return (false, None);
                }
                if job.frame.is_empty() && job.retries < 3 {
                    job.retries += 1;
                    return (true, None);
                }
                job.finalizing = true;
                let frame = std::mem::take(&mut job.frame);
                (false, Some((job.out.clone(), job.size, job.title.clone(), frame)))
            });
            if retry {
                let mut again = Settle::new(self.job);
                post_delayed_task(ThreadId::UI, Some(&mut again), 500);
                return;
            }
            if let Some((out, size, title, frame)) = work {
                let job = self.job;
                std::thread::spawn(move || {
                    let (ok, text) = match encode_capture(&out, size, &title, &frame) {
                        Ok(text) => (true, text),
                        Err(err) => (false, err),
                    };
                    let mut done = Captured::new(job, ok, text);
                    post_delayed_task(ThreadId::UI, Some(&mut done), 0);
                });
            }
        }
    }
}

/// Encode one already-read frame: palette histogram and WebP off the UI thread.
fn encode_capture(
    out: &std::path::Path,
    size: (i32, i32),
    title: &str,
    frame: &[u8],
) -> Result<String, String> {
    if frame.is_empty() {
        return Err("the page never painted".to_string());
    }
    let pal = palette(frame, size.0 as usize, size.1 as usize);
    let colour = pal
        .colours
        .first()
        .map(|(hex, _)| hex.clone())
        .unwrap_or_default();
    write_webp(out, size.0, size.1, frame)?;
    let colors: Vec<String> = pal.colours.iter().map(|(hex, _)| hex.clone()).collect();
    Ok(serde_json::json!({
        "ok": true,
        "title": title,
        "colour": colour,
        "background": pal.background,
        "colors": colors,
        "thumb": out.to_string_lossy(),
        "width": size.0,
        "height": size.1,
        "bytes": frame.len(),
    })
    .to_string())
}

wrap_task! {
    struct Captured {
        job: u64,
        ok: bool,
        text: String,
    }

    impl Task {
        fn execute(&self) {
            let answer = if self.ok {
                Ok(self.text.clone())
            } else {
                Err(self.text.clone())
            };
            finish(self.job, answer);
        }
    }
}

/// The page's colour palette and background, from its own pixels.
///
/// The background is the single colour covering the most of the frame — the mode of the 4x4 block
/// averages, so every block counts the same and the result is the area-largest single colour (white,
/// black, the page's own fill). A chip in the background's colour is invisible on the page it names,
/// so discard the background cluster and every neutral (white/black/grey) colour, and keep the
/// chromatic colours that remain by their share of those pixels. The first is the theme colour; the
/// rest are the palette a gradient chip can use. A page with no chromatic colour gets a contrasting
/// neutral instead — the rail's own grey is better than a lie.
struct Palette {
    background: String,
    colours: Vec<(String, f32)>,
}

fn palette(rgba: &[u8], width: usize, height: usize) -> Palette {
    let pixels = width.saturating_mul(height);
    if pixels == 0 || rgba.len() < pixels * 4 {
        return Palette {
            background: String::new(),
            colours: Vec::new(),
        };
    }
    let key_of = |r: u32, g: u32, b: u32| -> usize {
        (((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)) as usize
    };
    let rgb_of = |key: usize| -> (u32, u32, u32) {
        let r = (((key >> 10) & 0x1f) as u32) * 8 + 4;
        let g = (((key >> 5) & 0x1f) as u32) * 8 + 4;
        let b = ((key & 0x1f) as u32) * 8 + 4;
        (r, g, b)
    };
    let chroma = |r: u32, g: u32, b: u32| r.max(g).max(b) - r.min(g).min(b);
    let dist2 = |a: (u32, u32, u32), b: (u32, u32, u32)| -> u32 {
        let dr = a.0 as i32 - b.0 as i32;
        let dg = a.1 as i32 - b.1 as i32;
        let db = a.2 as i32 - b.2 as i32;
        (dr * dr + dg * dg + db * db) as u32
    };
    let hex_of = |(r, g, b): (u32, u32, u32)| format!("#{r:02x}{g:02x}{b:02x}");

    let mut counts = vec![0u32; 1 << 15];
    // Average 4x4 blocks before bucketing. Foreground text — especially subpixel-antialiased
    // black text — is a scatter of coloured 1px fringes; a block average mixes them back into the
    // background, while real theme-coloured areas (headers, buttons, panels) survive. This is how
    // the foreground gets removed instead of hunting its fringes one colour at a time.
    let block = 4usize;
    let mut blocks_total = 0u64;
    let mut by = 0usize;
    while by < height {
        let y1 = (by + block).min(height);
        let mut bx = 0usize;
        while bx < width {
            let x1 = (bx + block).min(width);
            let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u32);
            for y in by..y1 {
                for x in bx..x1 {
                    let i = (y * width + x) * 4;
                    if rgba[i + 3] < 16 {
                        continue;
                    }
                    sr += rgba[i] as u64;
                    sg += rgba[i + 1] as u64;
                    sb += rgba[i + 2] as u64;
                    n += 1;
                }
            }
            if n > 0 {
                let r = (sr / n as u64) as u32;
                let g = (sg / n as u64) as u32;
                let b = (sb / n as u64) as u32;
                let key = key_of(r, g, b);
                counts[key] += 1;
                blocks_total += 1;
            }
            bx += block;
        }
        by += block;
    }

    // The background is the area-largest single colour: the most frequent block average. It is what
    // the collector reports as the page background and what the scrollbar's follow-page colour is
    // derived from.
    let background = (0..counts.len())
        .max_by_key(|&k| counts[k])
        .filter(|&k| counts[k] > 0)
        .map(|k| (k, rgb_of(k)));
    let Some((bg_key, bg_rgb)) = background else {
        return Palette {
            background: String::new(),
            colours: Vec::new(),
        };
    };

    let mut candidates: Vec<(usize, u32)> = Vec::new();
    let min_blocks = ((blocks_total as f64) * 0.0005).ceil().max(1.0) as u32;
    for (key, &count) in counts.iter().enumerate() {
        if count == 0 || key == bg_key || count < min_blocks {
            continue;
        }
        let (r, g, b) = rgb_of(key);
        if chroma(r, g, b) < 24 {
            continue;
        }
        if dist2((r, g, b), bg_rgb) < 48 * 48 {
            continue;
        }
        candidates.push((key, count));
    }
    if candidates.is_empty() {
        // A page made only of white/black/grey has no accent to find. Answer with a neutral
        // grey-black that contrasts with its background instead of the background itself or nothing.
        let lum = 0.2126 * bg_rgb.0 as f64 + 0.7152 * bg_rgb.1 as f64 + 0.0722 * bg_rgb.2 as f64;
        let neutral = if lum > 140.0 { "#3a3a3a" } else { "#c8c8c8" };
        return Palette {
            background: hex_of(bg_rgb),
            colours: vec![(neutral.to_string(), 1.0)],
        };
    }
    let total: u64 = candidates.iter().map(|(_, count)| *count as u64).sum();
    candidates.sort_by_key(|c| std::cmp::Reverse(c.1));
    let mut all: Vec<(String, f32)> = candidates
        .into_iter()
        .take(16)
        .map(|(key, count)| {
            let share = if total == 0 {
                0.0
            } else {
                count as f32 / total as f32
            };
            (hex_of(rgb_of(key)), share)
        })
        .collect();
    // Anti-aliasing turns one accent into a long tail of 0.00x% buckets. Keep the colours that
    // actually cover the page (>=1%); if the page is only a scatter of colour, keep its first.
    let fallback = all.first().cloned();
    all.retain(|(_, share)| *share >= 0.01);
    if all.is_empty() {
        all.extend(fallback);
    }
    all.truncate(8);
    Palette {
        background: hex_of(bg_rgb),
        colours: all,
    }
}

/// A thumbnail's job is bytes per look: lossy WebP at 80, which is a fifth of what the same frame
/// costs as PNG and indistinguishable at strip size.
const THUMB_QUALITY: f32 = 80.0;

fn write_webp(path: &std::path::Path, width: i32, height: i32, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let encoder = webp::Encoder::from_rgba(rgba, width as u32, height as u32);
    let encoded = encoder.encode(THUMB_QUALITY);
    std::fs::write(path, &*encoded).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

/// End one job: record the answer, close its browser, and let finalize answer its caller.
fn finish(job_id: u64, answer: Result<String, String>) {
    let already = JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        let Some(job) = jobs.get_mut(&job_id) else {
            return true;
        };
        if job.done {
            return true;
        }
        job.done = true;
        job.answer = Some(answer);
        false
    });
    if already {
        return;
    }
    // Out of the callback and into a task: closing a browser from inside its own load handler is
    // re-entrancy CEF answers with a trap (measured: SIGTRAP the first time a page failed to load).
    let mut end = End::new(job_id);
    post_delayed_task(ThreadId::UI, Some(&mut end), 0);
}

/// The teardown itself: close the job's browser, or finalize it when there is nothing to close.
fn end_now(job_id: u64) {
    let browser = JOBS.with(|jobs| {
        jobs.borrow_mut()
            .get_mut(&job_id)
            .and_then(|job| job.browser.take())
    });
    match browser {
        Some(browser) => {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
            // `on_before_close` is what normally clears the job. A windowless browser whose close
            // never reports back must not leave its slot occupied for ever.
            let mut force = ForceEnd::new(job_id);
            post_delayed_task(ThreadId::UI, Some(&mut force), 1_500);
        }
        None => finalize(job_id),
    }
}

wrap_task! {
    struct ForceEnd {
        job: u64,
    }

    impl Task {
        fn execute(&self) {
            let same = JOBS.with(|jobs| {
                jobs.borrow()
                    .get(&self.job)
                    .is_some_and(|job| job.done)
            });
            if !same {
                return;
            }
            finalize(self.job);
        }
    }
}

/// Remove one job and hand its answer either to its waiting control request or to the standalone
/// loop. Embedded jobs never end the message loop; a standalone run ends it here.
fn finalize(job_id: u64) {
    let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().remove(&job_id)) else {
        return;
    };
    let answer = job
        .answer
        .unwrap_or_else(|| Err("the collector never produced an answer".to_string()));
    if let Some(reply) = job.reply {
        let _ = reply.send(answer);
        return;
    }
    RESULT.with(|slot| *slot.borrow_mut() = Some(answer));
    if !EMBEDDED.load(Ordering::Relaxed) {
        quit_message_loop();
    }
}

wrap_task! {
    struct End {
        job: u64,
    }
    impl Task {
        fn execute(&self) {
            end_now(self.job);
        }
    }
}

wrap_render_handler! {
    struct Painter {
        job: u64,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let size = JOBS.with(|jobs| {
                jobs.borrow()
                    .get(&self.job)
                    .map(|job| job.size)
                    .unwrap_or((1280, 900))
            });
            if let Some(rect) = rect {
                *rect = Rect { x: 0, y: 0, width: size.0, height: size.1 };
            }
        }

        #[allow(unsafe_code)]
        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            _type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let len = width as usize * height as usize * 4;
            // SAFETY: CEF hands over `width * height * 4` bytes of BGRA that live for this call.
            let pixels = unsafe { std::slice::from_raw_parts(buffer, len) };
            JOBS.with(|jobs| {
                if let Some(job) = jobs.borrow_mut().get_mut(&self.job) {
                    if job.done || job.finalizing {
                        return;
                    }
                    // CEF's byte order is BGRA; the encoder wants RGBA.
                    job.frame.clear();
                    job.frame.reserve(len);
                    for px in pixels.as_chunks::<4>().0 {
                        job.frame.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                    }
                    job.size = (width, height);
                }
            });
        }
    }
}

/// Keep the hidden capture's title useful when the page leaves `document.title` generic.
const TITLE_JS: &str = r#"
(() => {
  try {
    const pick = (sel) => {
      const el = document.querySelector(sel);
      return el ? String(el.content || el.textContent || '').trim() : '';
    };
    const host = (location.hostname || '').toLowerCase();
    const generic = (t) => {
      const s = String(t || '').trim();
      if (!s) return true;
      const low = s.toLowerCase();
      return low === host || low === 'mp.weixin.qq.com' || low === 'weixin official accounts platform';
    };
    const cands = [
      pick('meta[property="og:title"]'),
      pick('meta[name="twitter:title"]'),
      pick('#activity-name'),
      pick('h1'),
      document.title || '',
    ].map((s) => String(s || '').trim()).filter(Boolean);
    const chosen = cands.find((t) => !generic(t)) || cands[0] || '';
    if (chosen && document.title !== chosen) document.title = chosen;
  } catch (_) {}
})()
"#;

// The page-side decide-before-extract half: enabled profiles are matched in the same order the
// markdown reader uses (suffix > /regex/ > *, selector/text conditions on the live DOM), and only
// the best match's `generate_md` flag decides whether capture writes pages/<id>/index.md.
const MD_RULE_JS: &str = r#"
window.__skiff_md_wanted = function () {
  const host = (location.hostname || '').toLowerCase();
  const profiles = Array.isArray(window.__skiff_profiles) ? window.__skiff_profiles : [];
  const isRe = (s) => { const t = String(s || '').trim(); return t.length >= 2 && t.startsWith('/') && t.endsWith('/'); };
  const textOk = (pat, hay) => {
    const t = String(pat || '');
    if (!t) return true;
    if (isRe(t)) { try { return new RegExp(t.slice(1, -1)).test(String(hay || '')); } catch (_) { return false; } }
    return String(hay || '').includes(t);
  };
  let best = null, bestScore = -1;
  for (const p of profiles) {
    if (Number(p.enabled) !== 1) continue;
    const d = String(p.domain || '').trim();
    let score;
    if (!d || d === '*') score = 0;
    else if (isRe(d)) { try { score = new RegExp(d.slice(1, -1)).test(host) ? 100 : -1; } catch (_) { score = -1; } }
    else {
      const suf = d.replace(/^\./, '').toLowerCase();
      score = host === suf || host.endsWith('.' + suf) ? 1000 + suf.length : -1;
    }
    if (score < 0) continue;
    const sel = String(p.selector || '').trim();
    const txt = String(p.text || '');
    if (sel) {
      let node = null;
      try { node = document.querySelector(sel); } catch (_) { node = null; }
      if (!node) continue;
      if (txt && !textOk(txt, node.textContent || '')) continue;
    } else if (txt && !textOk(txt, (document.body && document.body.innerText) || '')) continue;
    if (score >= bestScore) { best = p; bestScore = score; }
  }
  return !!(best && Number(best.generate_md) === 1);
};
"#;

// Ask the load-end page for its markdown once: rules from the daemon in this process, markdown.js
// compiled in, then the page's own `__skiff_capture_now()` sends the payload to the daemon
// (`/page_md_capture`), which stores it under pages/<id>/index.md.
wrap_task! {
    struct ExtractMd {
        job: u64,
    }

    impl Task {
        fn execute(&self) {
            let browser = JOBS.with(|jobs| {
                let mut jobs = jobs.borrow_mut();
                let job = jobs.get_mut(&self.job)?;
                if job.md_sent {
                    return None;
                }
                job.md_sent = true;
                job.browser.clone()
            });
            let Some(browser) = browser else { return };
            let Some(frame) = browser.main_frame() else {
                return;
            };
            let url = crate::ipc::userfree_to_string(&frame.url());
            let rules = crate::ipc::daemon(&format!(
                "{{\"verb\":\"/extract_for\",\"url\":{}}}",
                json_str(&url)
            ));
            let answer = serde_json::from_str::<serde_json::Value>(&rules).ok();
            let rules_value = answer
                .as_ref()
                .and_then(|v| v.get("rules").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
            let pipeline_value = answer
                .as_ref()
                .and_then(|v| v.get("pipeline").cloned())
                .unwrap_or_else(|| serde_json::json!([]));
            let profiles_answer = crate::ipc::daemon(r#"{"verb":"/profile_list"}"#);
            let profiles_value = serde_json::from_str::<serde_json::Value>(&profiles_answer)
                .ok()
                .and_then(|v| v.get("profiles").cloned())
                .unwrap_or_else(|| serde_json::json!([]));
            let page_id = JOBS.with(|jobs| {
                jobs.borrow().get(&self.job).map(|job| job.page_id).unwrap_or(0)
            });
            let setup = format!(
                "window.__skiff_capture = {{job: {}, page_id: {page_id}}}",
                self.job
            );
            let profile_setup = format!(
                "window.__skiff_profiles = {profiles_value};{}",
                MD_RULE_JS
            );
            for script in [
                crate::ipc::MARKDOWN.to_string(),
                setup,
                profile_setup,
                format!("window.__skiff_rules && window.__skiff_rules({rules_value}, {pipeline_value})"),
                "window.__skiff_md_wanted && window.__skiff_md_wanted() && window.__skiff_capture_now && window.__skiff_capture_now()".to_string(),
            ] {
                frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
            }
        }
    }
}

/// A JSON string literal, quotes and backslashes escaped.
fn json_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

wrap_load_handler! {
    struct Loading {
        job: u64,
    }

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            // Some sites (WeChat articles are the reported case) leave `document.title` as a generic
            // platform/host string and put the real headline in OpenGraph metadata or the article
            // heading. The hidden browser is no different from the visible one here; pick a
            // meaningful candidate and write it back as the title so `on_title_change` reports it.
            let code = CefString::from(TITLE_JS);
            frame.execute_java_script(Some(&code), None, 0);
            // The same hidden render also carries the markdown extraction: text needs no pixels
            // (ADR-0007), and the DOM is already loaded here. Give the title script a head start
            // and let the payload travel to the daemon on the ordinary page channel.
            let url = crate::ipc::userfree_to_string(&frame.url());
            let wants_md = (url.starts_with("http://") || url.starts_with("https://"))
                && JOBS.with(|jobs| {
                    jobs.borrow()
                        .get(&self.job)
                        .is_some_and(|job| job.page_id != 0 && !job.md_sent)
                });
            if wants_md {
                let mut extract = ExtractMd::new(self.job);
                post_delayed_task(ThreadId::UI, Some(&mut extract), 150);
            }
            // The frame at load-end is usually the finished page, but fonts, webfont reflows and
            // lazy images land just after it — and a thumbnail of the wrong layout is worse than a
            // thumbnail 600ms late. A reader view (`skiff://reader/`) loads its content
            // asynchronously after load-end; the shell signals `/reader_painted` when its first
            // content is on screen and settles on that, with SETTLE_READER_MS as the fallback for a
            // view that does not signal (pdf.js renders its first page asynchronously).
            if crate::ipc::userfree_to_string(&frame.url()).starts_with("skiff://reader/") {
                let mut fallback = SettleFallback::new(self.job);
                post_delayed_task(ThreadId::UI, Some(&mut fallback), SETTLE_READER_MS);
            } else {
                arm_settle(self.job, SETTLE_MS);
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            // A failed iframe/ad resource is not a failed page: WeChat articles constantly reset a
            // promotional subresource (`file.daihuo.qq.com/...`), and aborting the capture on that
            // left whole articles with no thumbnail and no title. Only the main frame's error ends
            // the job.
            if frame.map(|f| f.is_main()) != Some(1) {
                return;
            }
            let text = error_text.map(CefString::to_string).unwrap_or_default();
            let failed = failed_url.map(CefString::to_string).unwrap_or_default();
            finish(self.job, Err(format!("{error_code:?} {text} — {failed}")));
        }
    }
}

wrap_display_handler! {
    struct Titles {
        job: u64,
    }

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(title) = title {
                JOBS.with(|jobs| {
                    if let Some(job) = jobs.borrow_mut().get_mut(&self.job) {
                        job.title = title.to_string();
                    }
                });
            }
        }
    }
}

wrap_life_span_handler! {
    struct Life {
        job: u64,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            // A windowless browser has no window to size it, so the client says how big the view is;
            // CEF paints nothing until it is told.
            // The size comes from `RenderHandler::view_rect`, so this is only the nudge that says
            // "the view exists, ask again": CEF paints nothing until a resize is announced.
            if let Some(host) = browser.host() {
                host.was_resized();
            }
            let id = crate::app::retain_browser(browser);
            JOBS.with(|jobs| {
                if let Some(job) = jobs.borrow_mut().get_mut(&self.job) {
                    job.browser = id;
                }
            });
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            // The collector has nothing left to do once its browser is gone. A standalone run
            // ends its process here; an embedded capture answers its control request and stays alive.
            let ours = JOBS.with(|jobs| jobs.borrow().contains_key(&self.job));
            if ours {
                finalize(self.job);
            } else if !EMBEDDED.load(Ordering::Relaxed) {
                quit_message_loop();
            }
        }
    }
}

wrap_client! {
    struct ShotClient {
        job: u64,
    }

    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(crate::app::request_handler())
        }
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Painter::new(self.job))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loading::new(self.job))
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Titles::new(self.job))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.job))
        }
        // The channel a window has, and for the same reason: a collector that renders with `--scripts`
        // runs the page's own scripts, and they ask the same verbs.
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if let Some(request) = crate::ipc::request_of(message.as_deref())
                && serde_json::from_str::<serde_json::Value>(&request)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("verb")
                            .and_then(serde_json::Value::as_str)
                            .map(|verb| verb == "/reader_painted")
                    })
                    .unwrap_or(false)
            {
                reader_painted(self.job);
                return 1;
            }
            crate::ipc::received(frame, message)
        }
    }
}
