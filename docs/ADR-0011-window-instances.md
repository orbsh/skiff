# ADR-0011 — Window instances: main and sidecar windows

Status: **Accepted** (2026-12-18). Supersedes ADR-0003 (swarm/nest window modes) and withdraws
ADR-0009 (tiling inside a tab).

## Context

The swarm/nest split from ADR-0003 did not describe a feature. Swarm existed because mudra could only
drive chromium `--app` windows through the window manager: one page per OS window was a limitation of
that shape, not a shape anyone chose. With CEF the window is ours, so the reason for swarm is gone, and
without swarm there is no nest to contrast it with — the two modes collapse into one thing: a window
holds a strip of tabs.

What remains true is that a reader sometimes wants two or three pages side by side. That used to be
swarm's job and it needed the WM to place, focus and size many windows. Two or three windows can be
arranged by hand; asking the compositor to manage workspaces, columns and widths for them was a
dependency we do not need.

## Decision

A window is a **window instance**: one OS window and one strip of tabs. Instances are numbered:

- `0` — **main**, the default. The window that owns the console tab's usual role; its title is
  `skiff — <page>`.
- `1..9` — **sidecar N**, the same shape (a strip with tabs), titled `skiff N — <page>`.
  A sidecar holds whatever tabs were opened in it; it has no console tab unless the reader opens one.

The instance number is the window's identity for the compositor and the daemon. It lives in the
title because a CEF window under XWayland has no `app_id` and its pid is xwayland-satellite.

**Main is a role, not a fixed window.** When main closes while sidecars live, the lowest-numbered
sidecar becomes main: its instance number becomes 0 and its title drops the tag. No other window is
renumbered. One process still owns every window and one profile (ADR-0002), so cookies, logins and
storage are shared.

A tab is **one browser view** again. The multi-pane tab model and `/tile_open`, `/tile_info` and
`/rail_activate {pane}` are removed (ADR-0009 withdrawn): layout inside a window is not ours to
compute, and tiling a link is opening a sidecar window for the WM to place.

### Destinations

A hint's destination defaults to **the window it was started in**, not to main:

| key | meaning |
| --- | --- |
| `s` | hint into this page (target = the current window instance) |
| `<digit>s` / `<digit>s` prefix | hint into window instance `0` (main) or `1..9` (sidecar N) |
| `S` | hint into a new tab of this window |
| `Alt+Shift+s` | hint into a background tab of this window |
| `o` / `O` / `Alt+o` | omnibar here / new tab here / new sidecar window |

When a digit names an instance, the status bar shows the typed digit to the left of the page
progress (background from `hintPrefixBg`) until the prefix is consumed or cancelled, waiting
`hintPrefixTimeout` milliseconds (default 3500, configurable 500–10000). The destination is
**explicit**:

A hint's label also carries its destination by case: typing the label in lowercase follows the
session's destination (here, tab, background tab, or the named instance); typing the same label as
an uppercase letter (`Shift`) opens the target in a **new sidecar window** through `/window_open`.
Index rows keep their `page_id` on that path; a text field or a plain button still does its normal
action. Label glyphs stay as configured (`hint { textUpper }` only changes drawing).


- target = current window → the hint behaves as in-place (`here`), as if no digit were typed;
- target ≠ current window → open a new tab there, raising that window; create sidecar N if it does
  not exist;
- a row in the index/`p` list that is already live in another instance is **moved** to the target
  instance; in the same instance it is only focused. A closed row is opened in the target instance.

`Alt+digit` moves the current page to window instance `0` (main) or `N` (sidecar N). The page keeps
its store row and browser identity: the old browser closes without `/page_close`, and the page is
reopened in the target instance (creating sidecar N when needed) with the same `page_id`, then the
target window is raised. The active-page mark and the session hold follow the page.

### New windows from pages

A page's own request for a new window — `target="_blank"` on a link, or `window.open` — is not a
window instance. skiff's instances (main and sidecars) are created only by its keys and verbs;
letting Chromium make a popup would produce a top-level window no strip, key table, session or store
knows. `LifeSpanHandler::on_before_popup` therefore cancels the popup (returns `1`) and opens the
target URL as a **new tab of the originating window** (foreground for a normal new-tab/new-window
disposition, background for `NEW_BACKGROUND_TAB`, e.g. middle-click). Non-web URLs (`mailto:`,
`about:blank` scripts) are dropped with a trace line. A link's target is the page's own markup:
Miniflux's external link only gets `target="_blank"` when its user preference
`open_external_links_in_new_tab` is on; without it the anchor has no target and navigates the current
tab, as any plain link does.

### Markers and state

The prefix mark on an index row and in the `p` list states the window instance, not a mode:

- **hollow square** — the page lives in main (`instance 0`);
- **four corners with the number inside** — the page lives in sidecar N.

The daemon pushes `/windows_changed {windows: [...]}` to every console window whenever the inventory
changes (register, report, unregister); the panel and omnibar draw the markers from that instead of
polling `/windows`. Each `/window_pages` report carries `instance` and `active_page`; the index
highlights every window's current page, so there can be several active rows at once and the instance
marker on the left already says which window each belongs to.

The session hold is per window: `{instance, console, tabs: [{id, url, title}]}` records. Restore
recreates one window per recorded instance; main is always restored, and an older flat page list
becomes one main window.

### The window-manager surface

Only one WM capability remains: **raising/focusing a window**. It is one seam
(`skiff_window::Desktop`, implemented in the daemon over `wm.rs`):

- niri: `niri msg action focus-window --id <id>`, where the window is found by its instance title
  (`niri msg -j windows`); other backends implement the same `raise(title, pid)`;
- no backend: CEF's own `bring_to_top` + `activate` remains the fallback (X11/macOS/Windows).

Removed from `wm.rs` and the design: explicit new-window placement, column-width or ratio memory,
workspace ownership/movement, window state/size constraints. `wm.rs` is reduced to listing windows
and focusing one. The launcher and the raise seam share the instance-title identity. Window
close/activation events remain CEF callbacks (passive); nothing in the tab, key, store, console or
session paths calls the WM.

The same `Desktop` seam carries the other OS service the browser process needs: the **clipboard**.
`yy`/`yt` read the address or title in the browser process (the pane's frame url and title) and write
it through `skiffd::os::set_clipboard` (`wl-copy`, fallback `xclip`/`xsel` on Linux; `clip.exe` on
Windows). A page-side write cannot be trusted from a browser-process keypress: `navigator.clipboard`
needs a renderer activation the page never got, `execCommand('copy')` refuses unfocused or hidden
documents, and a strict-CSP page may refuse the injected script. The old textarea + `execCommand`
path remains only as the fallback when no backend answers.

## Consequences

- Keymap: `hintWindow` (`Alt+s`) and `hintSwarmBg` (`Alt+Shift+o`, `Alt+Shift+w`) are deleted;
  `<digit>s` names a window instance and shows the typed digit in the status bar until consumed;
  `t` is unbound (it used to open a sidecar without naming where it would land). `omnibarWindow` keeps `Alt+o` and is
  described as sidecar;
  `Alt+digit` is a new action (`MoveTo`).
- A window without tabs closes with `z` on its last tab. `Z` closes the page, marks it unread, and
  returns to the index tab of the same window (opening a console tab there when it has none).
- No build flag or config toggle chooses a window model: there is one model.
- ADR-0003's principle that a window does not store a mode still holds — the instance number is a
  separate fact (its identity), not a behavior switch.
