# skiff — a keyboard-driven web skiff for navigating and refining information flows

> 中文：[README.zh-CN.md](README.zh-CN.md) · skiff —— 专为高通量信息流冲浪与提纯设计的全键盘纯净浏览器引擎。

skiff is mudra's successor. mudra drove a browser it did not own: it spawned chromium, watched its lock file, spoke CDP over a socket, polled `/json` for titles, and relayed every verb through an MV3 service worker — all of that because the renderer belonged to someone else. skiff owns the renderer: **CEF runs inside the `skiffd` binary**, in the process that hosts the windows, so the window, the keys, the error page, the popups and the network layer are ours to define instead of ours to work around.

Nothing about the model changes. A page is a store write first and a window second; pages live in a tag forest (multi-axis, no sessions) and are scored by importance and urgency, so the browser sorts the inflow instead of just showing it.

## Seamless mode: documents and feeds

Ordinary browsing treats PDF, EPUB and RSS as foreign formats: download the file, open a separate reader, paste the feed into another app. skiff calls its stance **seamless mode**: documents and subscriptions are pages like any other — same window, same key table, same store row, same tag forest and index.

- **PDF and EPUB** open inside the window at `skiff://reader/` (pdf.js for PDF; zip-served chapters in script-disabled iframes for EPUB). Progress, table of contents, find, hints, links, bookmarks and markdown export use the normal key table; a bookmark is an index row, and a book has one root row with sidecar views as subtree copies. Local files and remote PDFs are read in chunks (remote PDFs by HTTP Range); reader settings (font size, line width, theme, zoom, remote assets) live in the `reader { }` config group. `read --raw <pdf>` hands a form/JS PDF to Chromium's own viewer.
- **Markdown** files (`file://*.md`, e.g. exports and agent briefs) open through the same reader (`skiff://reader/`): the browser serves the text, the shell renders headings, inline marks and links, nested lists, blockquotes, fenced code, GFM tables and rules; headings are the table of contents and chapter walk, reading position and bookmarks work like an ebook's, frontmatter `title` names the page and `M` returns to the page its `url` names. The index type filter counts Markdown as ebook.
- **RSS and Atom** are subscribed with the omnibar command `feed <url>` (or `/feed_add`). One feed is one page row; opening it shows a two-column feed page (entry list left, entry preview right). Entries are feed content, not page rows — opening an entry in a new page is what creates a child row. The daemon refreshes by conditional GET on a 30-minute cadence and `/feed_refresh` forces a refresh. The index type filter distinguishes all / web / rss / ebook; the source keeps tags, rank, comments, pin and delete like any page.

The design records are `docs/ADR-0012-reading-documents.md` and `docs/ADR-0013-feeds.md`.

## Window instances: main and sidecars

A window is a **window instance**: one OS window and one strip of tabs. Instance `0` is **main**
(title `skiff — <page>`); `1..9` are **sidecar N** (title `skiff N — <page>`). When main closes while
sidecars live, the lowest-numbered sidecar becomes main. There is no window mode and no split inside a
tab (ADR-0011 supersedes ADR-0003 and withdraws ADR-0009): two or three windows side by side are simply
separate instances, arranged by the window manager.

A followed link's destination defaults to the window it was started in; a digit prefix names another
instance, and `Alt+o` opens a new sidecar:

    s           follow a link here (this window), lowercase labels
    1s ... 9s   follow it into sidecar N (0s into main); sidecar N is created if absent
    S           ... in a new tab of this window, uppercase labels
    Alt+s       ... in a background tab of this window, uppercase labels
    Alt+digit   move the current page to that window instance

`t` is unbound: a sidecar reached by hint is always named by its digit, never spawned blindly.

`o` / `O` / `Alt+o` are the omnibar's answer to here / new tab / new sidecar. The index row marker and
the `p` list show the instance: a square for main, four corners with the number for sidecar N. The whole
key table, and the keys deliberately left free, are in `docs/ADR-0006-strip-and-rail.md` and
`docs/KEYS.md`.

## One process per thing

`skiffd` is one binary with two processes, each the only owner of one thing:

- `skiffd run` — the daemon. It opens the store, binds `$XDG_RUNTIME_DIR/skiffd.sock`, and answers the verbs the CLI, the console and the windows speak. It never boots a renderer, and nothing about it needs a screen.
- `skiffd browse` — the browser process. It boots CEF, owns the profile, and **every window of the session is a window of it**: one profile means one cookie jar, so two windows see the same logins. It opens no store — pages are rows it reaches over the daemon's socket, exactly as the CLI does.

The console is not a third thing. It is a tab (`skiff://panel/`) among the others, so closing it kills nothing: not the store, not the other windows, not the keys.

**Opening a window is a verb, not a second boot.** `skiffd window <url>` asks the browser process that is already running — `/window_open` on `$XDG_RUNTIME_DIR/skiffd-window.sock`, beside the daemon's socket — and starts one only when nothing answers. With a url it opens a **new tab in the current window** when one exists (the focused window, else main, else the first) and makes a window only when there is none; `Alt+o` / a digit-prefixed hint request a sidecar window of their own. With no url it is the browser as you left it: the last session's window instances restored when this call starts the process, and the index page when a process is already up, because a window full of pages that are already on screen would be a duplicate. The reverse direction is the same protocol with the connection kept: a window registers, and the daemon pushes ordinary verbs (`/focus_page`, `/tab_open`) down that lease. Clicking a row's title in the index uses the same verb: a held row is focused (raising its window), and a closed or unheld row opens as a tab in that console's window, never as a new window.

`skiffd check`, `save`, `md` and `collect` never create a window. The CLI verbs `open`, `ui`, `ctx`, `tag` and `adblock` are thin clients of the daemon's unix socket too: `open <url>` asks for `/open`, `ui <view>` routes `/console_view` to the console window, `ctx [name]` reads `/forest` or switches via `/ctx_set`, `tag` edits the forest and `adblock` edits the store's rules. When a browser process is running, `collect`/`md` and background thumbnails are captured inside that process over its control socket (`/osr_capture`, `/osr_batch`) on the same profile, so a saved or exported page sees the session the windows already have; otherwise they use the same profile root as a fresh CEF process. Why the windows live in one process of their own — and why a window per process was built and then given up — is `docs/ADR-0002-one-process.md`; the off-screen half is `docs/ADR-0007-offscreen-collect.md`.

## Documents

- `PLAN.md` — the ledger: what is done, what is open, what "done" means for each item.
- `docs/ADR-0001-own-the-renderer.md` — CEF in-process, and what it costs.
- `docs/ADR-0002-one-process.md` — the daemon owns the store, one browser process owns the windows, a window is a verb.
- `docs/ADR-0003-window-modes.md` — superseded by ADR-0011: swarm / nest, and the hint destinations.
- `docs/ADR-0004-surfaces.md` — what one process does and does not remove: CEF IPC for the console, one handler table over a socket and optional loopback HTTP, and the two hook carriers (stdio decides, HTTP notifies, the store carries standing policy).
- `docs/ADR-0005-omnibar-keys.md` — why the omnibar is `o`, and where its second pair of names (`q`/`Q`) sits.
- `docs/ADR-0006-strip-and-rail.md` — the window as a strip of tabs, the strip as a rail, and the key table.
- `docs/ADR-0007-offscreen-collect.md` — rendering a page with no window, and what a thumbnail costs.
- `docs/ADR-0008-markdown-export.md` — the page as markdown.
- `docs/ADR-0009-tiling-blocked.md` — withdrawn by ADR-0011: a tab split into panes, and the geometry CEF will not give us.
- `docs/ADR-0010-saving-a-link.md` — filing a link before anything renders.
- `docs/ADR-0011-window-instances.md` — main and sidecar window instances, digit-prefixed hints, page moves, and the one remaining WM seam (raise).
- `docs/ADR-0012-reading-documents.md` — reading PDF and EPUB: skiff-owned reader view, `skiff://reader/`, pdf.js and zip-served EPUB, reading position, reader keys.
- `docs/ADR-0013-feeds.md` — RSS/Atom subscriptions as page rows: source and entry rows, derived `kind`, conditional refresh, cadence.
- `docs/ADR-0014-extractor-pipelines.md` — extraction as staged rules over a document model: default pipeline, matched hooks, priority layers, block model.
- `docs/MIGRATION.md` — what is copied from mudra verbatim, and in which order.
- `docs/SCHEMA.md` — the okm/fjall store layout (namespaces, indexes, state slots), adapted from mudra's schema contract.
- `docs/KEYS.md` — the keymap and config reference: destinations, default keys, key sequences, the omnibar, config layers and groups.
- `docs/EXTENSIONS.md` — extension carriers (stdio decides, HTTP notifies, the store carries standing policy), hooks and ad rules; status table marks which P4b pieces are open.
- `docs/EXTRACTION.md` — how extraction works: default pipeline, layered rules and priority, stages and block model, md/json targets, maintaining rules.
- `docs/WINDOWS.md` — the Windows handoff: the scope restriction for the Windows agent, the platform seams (`skiff-ipc`, `os/windows.rs`), and the debugging checklist.

## Build

Development uses `nix develop` (the dev shell exports `CEF_PATH` and the runtime library path and carries `nodejs` + `typescript` + `esbuild`). Run `crates/skiff-panel/ui/build.sh` to compile the console and the shared page widgets (Solid + TypeScript; writes `crates/skiff-panel/dist`), then `cargo build -p skiffd --features window`. A precompiled release package is built with `nix/build-prebuilt.sh` (release binary + CEF distribution published to the local mirror, `nix/prebuilt.json` rewritten) followed by `nix build .#skiff`: the package lays out CEF beside the binary and wraps `skiffd` with `CEF_PATH` and the runtime libraries, compiling nothing in nix.

## Status

Pre-alpha, and running: the store, tag forest and console are copied from mudra; the console is a Solid + TypeScript app served from `skiff://panel/`; a window is a strip of tabs whose rail and scrollbar are injected page scripts; a window instance is main or sidecar N, with page moves, digit-prefixed hints and per-window session restore; PDF and EPUB open in the in-window reader; a RSS/Atom feed is one page row with a two-column list/preview page (entries are not stored rows until opened in a page); the key table is mudra's whole set under test.

Not there yet: the background forms of the omnibar destinations; the launcher's focus lookup against the instance-title identity; and real-window verification of the sidecar flows (window raise via `Desktop`, per-window state push) — the protocol and unit tests pass, but the CEF window path is checked by reading, not by hand. Data is copied from mudra, not migrated.
