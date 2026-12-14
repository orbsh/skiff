# skiff — a keyboard-driven web skiff for navigating and refining information flows

> 中文：skiff —— 专为高通量信息流冲浪与提纯设计的全键盘纯净浏览器引擎。

skiff is mudra's successor. mudra drove a browser it did not own: it spawned chromium, watched its
lock file, spoke CDP over a socket, polled `/json` for titles, and relayed every verb through an
MV3 service worker — all of that because the renderer belonged to someone else. skiff owns the
renderer: **CEF runs inside `skiffd`**, so the window, the keys, the error page, the popups and the
network layer are ours to define instead of ours to work around.

Nothing about the model changes. A page is a store write first and a window second; pages live in a
tag forest (multi-axis, no sessions) and are scored by importance and urgency, so the browser sorts
the inflow instead of just showing it.

## Two window modes, mixable

- **swarm** — one window per page, tiled and filed by the window manager. This is what mudra does
  today and it stays: for reading a flood, a column per page is the point. It asks the WM for
  workspaces and widths (a *capability*, not a dependency: without a WM it degrades to plain windows).
- **integrated** — one main window holding the pages as tabs, like an ordinary browser. For the
  long tail: checking three things, comparing two pages, keeping one open while scrolling another.

The console is the main window in both modes. Hints decide where a link lands, and each destination
has a foreground and a background form:

    hint          open in place                    (today's `hint`)
    hintTab       open as a tab in the main window
    hintTabBg     ... in the background
    hintSwarm     open as its own window, focused  (today's `hintNew`)
    hintSwarmBg   ... in the background

## One process

`skiffd` is the process: store, tag forest, recall index, extension bus, and the CEF browser process
that renders every window. The main window is one of its windows — a face, not a host. `skiff` is the
CLI and talks to it over a local socket. Why the windows are not a separate service is
`docs/ADR-0002-one-process.md`; the alternative puts back the exact boundary that made mudra fragile.

## Documents

- `PLAN.md` — the ledger: what is done, what is open, what "done" means for each item.
- `docs/ADR-0001-own-the-renderer.md` — CEF in-process, and what it costs.
- `docs/ADR-0002-one-process.md` — why the daemon is the process and the main window is not the service.
- `docs/ADR-0003-window-modes.md` — swarm / integrated / mixed, and the hint matrix.
- `docs/ADR-0004-surfaces.md` — what one process does and does not remove: CEF IPC for the console, one
  handler table over a socket and optional loopback HTTP, and the two hook carriers (stdio decides, HTTP
  notifies, the store carries standing policy).
- `docs/MIGRATION.md` — what is copied from mudra verbatim, and in which order.

## Status

Pre-alpha: the documents above are the design; no code yet. The first slice is a copy of mudra's
store, tag forest and console into this workspace, running on CEF with the window, keys and error
page owned by `skiffd`. Data is copied, not migrated.
