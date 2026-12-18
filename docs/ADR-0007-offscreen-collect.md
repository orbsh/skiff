# ADR-0007 — Off-screen rendering: what needs pixels, and what does not

Status: accepted (2026-12-14).

## The question

Thumbnails, a real dominant colour, markdown extraction, AI summarising: which of these needs a
renderer at all, and which needs *pixels*? The answer decides whether the whole collect path has to pay
for off-screen rendering or only part of it does.

## What needs pixels

A native CEF window gives the browser process nothing to look at: 158.0.7's public headers expose no
screenshot and no bitmap, and `CefViewDelegate` has no paint hook. A thumbnail therefore has exactly two
sources — windowless rendering in this process, or an external screenshot tool pointed at a visible
window (which means a window that appears and takes focus).

Windowless rendering it is. And the dominant colour comes with it: one frame, two answers.

## What does not need pixels

`execute_java_script` and `CefFrame::GetSource` work on any browser, visible or not. So:

- **markdown extraction** runs against the browser that already has the page — no second render;
- **conversion** (readability, HTML→markdown) is text work in this process;
- **AI processing** is an HTTP request to whatever service; no browser is involved at all.

Which is why "extraction, AI, everything goes down this road" is wrong as a blanket rule: only the pixel
half does. Saying so matters, because otherwise every collect pays a full second render for data the
visible tab already holds.

## Shape of a collector

- `Settings::windowless_rendering_enabled = 1` — process-level, and CEF refuses to create a windowless
  browser without it. It does not change how native windows render.
- `WindowInfo::SetAsWindowless(0)` — per browser. OSR is a property of the browser, not a mode of the
  process.
- `RenderHandler::view_rect` + `CefBrowserHost::WasResized()` — a windowless browser has no window to
  size it, and CEF paints nothing until its view has a size.
- `on_paint` hands over BGRA; the frame is flipped to RGBA and the last one is kept.
- `on_load_end` then a short settle (600 ms), because fonts, reflows and lazy images land after the load
  event, and a thumbnail of the wrong layout is worse than one that is late.
- a watchdog (15 s), because a page that never finishes loading must not hang the daemon.
- `CloseBrowser(1)` when done; the loop ends with the last browser.

**One process is the point — and it has to be the browser process.** The collector shares the running
`RequestContext`, and therefore the session: a page behind a login is already logged in, cookies need no
export, and there is no `SingletonLock` to fight. This retires the dance mudra needed for an external
headless Chrome — copying the profile directory with reflinks before every collect.

An earlier build did not honour this: `collect`/`md` booted their own CEF process on the `cef-cache` root
while the windows used `cef-cache/profile`, so background capture was a cold cookie jar. WeChat answered
环境异常 in the background while the same URL worked in a window. The landed shape is:

- `skiffd browse` boots with `windowless_rendering_enabled = 1` and answers `/osr_capture` and
  `/osr_batch` on its control socket; the hidden browser is created inside that process, on the same
  profile and `RequestContext` as the windows. The capture job carries a reply channel, closes its hidden
  browser, answers the control request, and leaves the message loop running (a standalone `collect` has
  no reply and quits as before).
- `skiffd save`, activation captures, `/shot`, `skiffd collect` and `skiffd md` ask the running browser
  process over that socket first. Only when no browser process is alive does an offline collector boot on
  the same `cef-cache/profile` root, so its cookies carry into the next browser start.
- Batch export inside the browser process needed the same `/export_md` wrapper as the offline batch:
  `ipc::set_invoke` notes `batch::note_export()` when a page's export reaches the daemon.

Measured: with the browser running, `/osr_capture https://mp.weixin.qq.com/s/QZUbvuubQrCJ6B6pZLwouA`
wrote a 4608000-byte frame whose screenshot is the full article (title, author, code blocks), not the
环境异常 page; the result title was still the platform's generic `Weixin Official Accounts Platform`
at the 600 ms settle. That title path was fixed on 2026-12-16: `on_load_end` injects `TITLE_JS`, which
writes a non-generic `meta[property=og:title]` / `#activity-name` / `h1` back to `document.title` for
`on_title_change` to report, and `on_load_error` only ends the capture on a main-frame failure (a
WeChat promo iframe resetting used to abort the whole capture).

## Measured

```
$ skiffd collect file:///…/tabtest.html --out thumb1.png
{"bytes":4608000,"colour":"#2c4c7c","height":900,"ok":true,"title":"rail one","width":1280}
```

The page's CSS background is `#2b4f7f`; the bucket histogram lands within one or two per channel, and the
PNG is the page (37 KB, the actual layout, not a CSS guess).

Two corrections to the design brief this ADR came with:

- **OSR does not remove the display requirement on Linux.** Without `DISPLAY` it dies at
  `ui/aura/env.cc: The platform failed to initialize`. CEF's windowless rendering still initialises the
  platform, so a server-side collector runs under Xvfb (or any X server). This was measured here, not
  assumed.
- **`--headless` is not a CEF mode.** CEF's model is OSR; Chromium's headless switch is not part of its
  API surface, and this CLI cannot forward it (`clap` rejects unknown arguments). Left untested rather
  than claimed.

## A collector renders no chrome, and the flag has to cross a process boundary

Hints, omnibar, rail and scrollbar are for a reader; a screenshot wants none of them. The obvious
implementation — a process-static set before boot — does not work, and the way it fails is instructive:
page scripts run in a **renderer child**, which never sees a static in the browser process. The flag rides
on the browser's `extra_info` dictionary instead and is read in `RenderProcessHandler::on_browser_created`,
the renderer's own first callback. `skiffd collect --scripts` flips it, which is how the rail and the
scrollbar get inspected without a window manager in the way — and that path is worth keeping, because
screenshotting a real window through a compositor proved unreliable in ways the render itself is not.

## Cost

A capture is a full second render of that page: 1280×900, 4.6 MB of RGBA in one frame. For a store of
141 pages that is a batch job, not a per-load tax — capture on collect, never on navigation.

## The rail's colour, again

The two sources answer different questions: `meta[theme-color]` is what a page *says* it is; the OSR
histogram is what it *looks like*. The page-side heuristic (ADR-0006) stays — it is free and runs in the
tab you already have — and the collected sidecar (`<data>/thumbs/<id>.json`, `{background, colors}` from the
4×4-block histogram) fills the rail through `/page_palette` when `strip { gradient true }` is set, and
supplies the hover preview's `<id>.webp`. `background` is the area-largest single colour (the mode of the
block averages), reported by the capture alongside the chromatic palette; the scrollbar's `page` colour
mode reads it through `/page_palette` and derives its line colour from it.

## Not decided here

Where the artefacts live was settled with the implementation: beside the store under
`~/.local/share/skiff/thumbs/`, `<id>.webp` for the thumbnail and `<id>.json` (~1 KB) for the palette, as
derived files that are rewritten/removed with the thumbnail. The collector writes lossy WebP (quality 80),
not PNG; the store takes no blob for either.
