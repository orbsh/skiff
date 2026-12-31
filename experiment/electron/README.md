# Electron shell probe (experiment/electron-shell)

A throwaway trial of Electron 45 as skiff's shell, answering the questions that decide whether the
CEF shell can be replaced: frameless window, a JS-drawn floating rail, the rail as one layer, a custom
tab bar, and the external seams (daemon socket, `skiff://`, blocking, popups, keys, control socket,
offscreen collect).

It is a probe, not a port. `crates/**` is untouched: no Rust was removed and no store/daemon code moved.

## Run

```sh
E=$(nix build nixpkgs#electron --no-link --print-out-paths)/bin/electron   # 45.4.1 here
export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1             # a niri session

$E --ozone-platform=wayland experiment/electron/main.js                    # interactive: 1 window, 3 tabs
$E --ozone-platform=wayland experiment/electron/main.js --selftest --out /tmp/electron-probe
```

The self-test writes `selftest.json` and `page.png` / `tabbar.png` / `rail-hover.png` (logical size at
the display's device scale factor) and exits.

Files: `main.js` (windows, tabs, IPC, protocol, sockets, self-test), `preload-page.js` (the
`__skiff_invoke` bridge), `preload-chrome.js` (chrome view bridge), `chrome/tabbar.*`, `chrome/rail.*`.

## Answers as measured (2026-12-31, Electron 45.4.1, niri Wayland, scale 1.75, live skiffd running)

**1. Frameless — yes.** `new BaseWindow({ frame: false })` removes the OS title bar completely; the
window is the content. niri saw it as a normal toplevel (title `skiff — electron probe`, `app_id`
`electron`, tiled by niri at 873×1091 like the CEF window). Bounds are logical DIPs; captures came back
1528×1850 for 873×1091 lying at 1.75× device scale — Chromium renders at the true fractional scale
(the WebKitGTK blur does not exist here). The final app would set its desktop name / `app_id` and put
`skiff` / `skiff N — <page>` in the title the way the launcher expects (ADR-0011).
Not tested: `-webkit-app-region: drag` with a real pointer (the property is on the tab bar), shadows,
rounded window corners.

**2. A JS-drawn floating rail — yes.** The rail is a transparent `WebContentsView`
(`setBackgroundColor('#00000000')`) added on top of the page views, drawing HTML/CSS at the left edge:
4 px chips, 4 px gaps, max length 120, centred, active full opacity / others 0.5, hover card with the
tab's colour swatch and title. Measured: one `#rail` node, 3 chips with the tab titles, opacities
`[1, 0.5, 0.5]`; hovering widened the view `8 → 220 → 8` and showed the card (`display:block`,
text `probe console`).

*The one real cost:* a native view has no per-pixel click-through API. The overlay cannot cover the
whole page while idle (it would swallow the page's pointer); it stays a narrow hit column (8 px,
the CEF rail's `inset + width`) and the main process widens it on `mouseenter` so the preview card has
room, shrinking on `mouseleave`. That is the same hit area the injected rail already has, so the
behaviour matches; it just lives in bounds arithmetic instead of CSS `pointer-events`.

**3. Singleton — one rail view per window, not one per tab.** Measured: 5 tabs → still one `#rail`,
`pagesWithOwnChrome: 0` (pages have no rail in their own DOM at all); switching a tab never
re-injects or re-renders chrome. A second window instance has its own single rail (one `#rail`,
1 chip). Formally a `WebContentsView` belongs to one `BaseWindow`, so there is no cross-window
single view; the state is one snapshot in the main process pushed to each window's rail — which is
strictly stronger than today's "one state, N per-page copies" and needs no `rail_apply_script`
fan-out at all.

**4. Custom tab bar — yes.** A second `WebContentsView` at the top (34 DIP) draws plain HTML tabs:
colour dot, title, close ×, `+` new tab, `+win` new window. Measured: 3 tabs, active tab marked,
buttons present, screenshot shows the bar. Adding chrome is adding a view; a tab bar shifts the page
views down by 34, the rail overlays without shifting (both were drawn in the probe).

**5. External interaction and extensions**

- **Page ↔ app bridge.** `preload-page.js` exposes the same names the CEF V8 handler injects —
  `__skiff_invoke(id, json)` (fire and forget), `__skiff_on_answer(cb)`, `__skiff_id()` — over
  `ipcRenderer` + `contextBridge`; no synchronous IPC. The main process is Node and speaks the
  daemon's newline-JSON unix socket unchanged. Verified against the running daemon:
  `{"verb":"status"}` → `{"ok":true,"pid":3594605,"exe":"…/skiffd","ctx":"inbox","open_pages":290}`.
- **Control socket.** `net.createServer` on a unix path answers `/window_open` by opening a tab;
  an external client got `{"ok":true,"tab":5,"tabs":5}`. The real path would be
  `$XDG_RUNTIME_DIR/skiffd-window.sock` (the probe used a scratch path so the live session was not
  touched).
- **`skiff://`.** `protocol.registerSchemesAsPrivileged({standard, secure, supportFetchAPI,
  corsEnabled, stream})` + `protocol.handle`; `skiff://probe/console` loaded with its title and could
  `fetch`. Same privilege set as `app.rs`'s scheme options.
- **Request blocking.** `session.webRequest.onBeforeRequest` cancelled `https://blocked.example/ads.js`
  (6 blocks logged, page `fetch` rejected). One listener in main replaces `OnBeforeResourceLoad`.
- **Popups.** `setWindowOpenHandler` + deny opened a tab instead: `window.open` grew tabs 3 → 4,
  titled `popup target`.
- **Keys before the page.** `webContents.on('before-input-event')` with `preventDefault`: `j` switched
  tabs (1 → 2), was counted handled, and the page's `keydown` log stayed empty; an ordinary `a` still
  reached the page (`["a"]`). Tested with `sendInputEvent`; real modifiers/repeat/IME and the
  Shift+letter quirk are still to check on hardware.
- **The extension plane does not move.** Store hooks (ns 18), induction guests, the HTTP carrier, the
  event log, the `before_navigate` gate and `exec_js` all live in `skiffd`; the shell is only another
  unix-socket client, so Electron changes nothing there.
- **Injected chrome scripts.** Page-anchored overlays (hint, find, reader hooks) stay preload /
  `executeJavaScript` scripts with the same `__skiff_invoke`; window chrome (rail, tab bar, possibly
  status bar / omnibar) becomes chrome views.
- **Offscreen collect.** A hidden `BrowserWindow({show:false, webPreferences:{offscreen:true}})`
  renders without a visible window: first `paint` arrived, `capturePage()` returned 800×600 with the
  page's text drawn. An unattached `WebContentsView({offscreen:true})` did **not** render (0 paints,
  0×0), and `capturePage()` on a detached/background view throws `Current display surface not
  available for capture` — so the collector's shape is a hidden offscreen `BrowserWindow`, and
  screenshots of a view need it attached and visible.

## What is not answered

The 11k-line `skiff-window` policy layer (key state machine, window instances, session restore,
error page, popup anchoring, reader/markdown glue) is not ported in this probe. Nothing about drag
regions, native menus, IME, sprites/popups, DevTools or Wayland window rules was verified.
