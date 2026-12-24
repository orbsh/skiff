# ADR-0012 — Reading PDF, EPUB and Markdown in skiff

Date: 2026-12-19  Status: **Accepted** — Phase 1 (PDF reader), Phase 2 (EPUB reader), Markdown reader, the `reader { }` config group, book markdown export, the `read --raw` escape hatch and remote PDF Range streaming implemented.

## Context

The reader wants to read documents, not only web pages, in the same window model: a book should be a page row with tags, ranks, a comment and a reading position, opened as a tab whose rail, status bar, scrollbar, `/` find and key table all work. Neither format is a web page: PDFs are a binary layout format and EPUBs are a zip of XHTML chapters, opf metadata and resources. A Markdown file is plain text already, but Chromium shows it as one `<pre>` with no outline, reading position or bookmarks; seamless mode means it reads through the same reader as the other documents.

CEF ships Chromium's PDF viewer and it works in this CEF build: an off-screen `skiffd collect` of a local PDF rendered the page with Chromium's own toolbar and thumbnail sidebar. But the capture had no rail and no status bar. The viewer is a component extension page with its own toolbar and its own keyboard model; skiff's injected page scripts and pre-key table do not act on it, and EPUB has no built-in support at all. So the built-in viewer is not the reader's page — it can only be an escape hatch for forms or PDF JavaScript later.

## Decision

skiff owns the reading surface. A book is an ordinary page row whose url is the document address (`file:///…/book.epub`, `https://…/paper.pdf`, `file:///…/note.md`); the view that renders it is a skiff-written reader page served from the binary. PDF is rendered with a vendored pdf.js; EPUB is served straight out of its zip as XHTML chapters in same-origin iframes stacked into one continuous scrolling document; Markdown is rendered by the reader shell itself from the served text, with its headings as the outline.

### Identity and entry

The row's url is the document url. Every open path goes through either `Strip::open_with_opener` (new tabs: omnibar, hints, `/tab_open`, `/reopen`, session restore, CLI) or `RequestHandler::on_before_browse` (navigation inside a tab); both recognise a document url by its `.pdf`/`.epub`/`.md` suffix (query and fragment ignored) and load the reader view instead of the document, while keeping the document url as the pane's identity. `on_load_start` reports the document url on `/page_open` and in the session hold, so the store row, the index, pinned-page dedupe and restore all name the book, never the internal reader url.

The reader view is `skiff://reader/?doc=<id>`, where `id` is a browser-process handle to the document source. The `skiff` scheme keeps its existing registration; its factory routes on host: `panel` is the console, `reader` is the reader shell and its document resources. Shell and document resources share a host so EPUB chapter iframes are same-origin with the shell (height measurement, link interception, find and hint penetration); `reader` is a different origin from `panel`, so console storage and styles stay isolated. The shared scheme is registered standard + secure + CORS/fetch enabled and deliberately not `LOCAL`: a local-scheme document gets an opaque origin, which would make the EPUB chapter iframes cross-origin to the shell and defeat that same-origin access.

Local paths (`~/…`, `/…`, `./…`, `../…`) typed in the omnibar or `read <path|url>` (an omnibar command) name a local file; the browser process resolves the path to `file://` (expanding `~`, relative to its cwd, canonicalising, percent-encoding) through `/resolve_path`, and `/tab_open`, `/window_open` and `/open_in` resolve path-like urls at the window boundary. The session hold accepts `http*` and `file://` in its three filters (`verbs.rs::held_page`, `verbs.rs::session`, `app.rs::hold_page`), so a local book comes back after a restart.

The book's main entry row is the single root for that document: opening the same document from any entry path resolves to this one row (a closed root is revived under its own id with no opener) and never creates a second root; the row cannot be deleted while pinned. The root is a pinned row with no browser target (a container, not a tab); each open pane lands a view row under it carrying the browser target, so the root does not forbid a second view: the same document can be opened in another window (sidecar) for side-by-side reading, each window holding its own view, and the index shows the per-window views as copies under the root — two windows open on different pages show two rows in the subtree while the root stays one. The pin filter still tests every row's own pin flag explicitly, so a pinned book does not pull its unpinned chapter or view rows into the pinned view.

### Chapters and bookmarks as rows

The main entry carries one fixed title, the document title. The book's internal bookmarks become index rows: each bookmark is a child row titled with the chapter title, and the child rows nest by the book's own outline levels (a/b/c), carried by `parent_id`. Rows are created lazily — only chapters the reader marks exist in the store; the unmarked entries of the table of contents are never written.

The reader's status bar gains a bookmark control directly after the pin control. Marking the current chapter creates the child path a/b/c for that chapter on the spot, creating the missing ancestors on the way so the index shows the outline hierarchy, and nothing for the unmarked chapters. Opening a chapter row focuses a live view of the book and tells it to jump to the row's locator (`__skiff_reader("goto", locator)`, with `pdf:<page>:<fraction>`, `epub:<spine>:<fraction>` or `md:<heading>:<fraction>`); when no view is live it opens the book at that locator in a new view. A document with no outline (a PDF without bookmarks) marks flat page numbers as its child rows; an EPUB without a table of contents marks flat section numbers. In a chapter with nested outline entries, an entry counts as current only after its anchor is reached, so the top of a chapter bookmarks the chapter, not its first nested section.

### Serving bytes

`skiff://reader/` is the static shell (`crates/skiff-panel/ui/reader/{index.html,reader.css,reader.js,md.js,epub.js}`, embedded with `rust_embed`; pdf.js 5.6.205 is vendored under `ui/vendor/pdfjs/`). `skiff://reader/doc/<id>/<entry>` serves document bytes from the browser process:

- Local file: read from disk; the reader shell requests 64 KiB chunks with `?range=start-end` (200 plus `X-Skiff-Total`) so large books are not loaded whole.
- Remote PDF: each range chunk is fetched in the browser process through CEF's `urlrequest_create` with the profile's request context (cookies, proxy switch and disk cache are the session's), one HTTP Range request per chunk, then served as a 200 chunk with `X-Skiff-Total`. Remote EPUB still fetches the whole archive once (zip needs random access) with a 256 MiB cap and a progress state.
- EPUB: entries are read out of the zip by normalised archive path (rejecting `..` and anything outside the root), with a MIME type by extension. XHTML and CSS responses carry `CSP: script-src 'none'; default-src 'self' data: blob:; style-src 'self' 'unsafe-inline'` (inline styles stay allowed because books style chapters inline): book scripts cannot run and remote resources are blocked by default; the shell parses `META-INF/container.xml`, the OPF and the NCX/nav through `DOMParser` to get metadata, spine order and the table of contents. Fixed-layout and content-encrypted EPUBs are refused with a clear message; font obfuscation is allowed.
- Markdown: `/doc/<id>/file` serves the source text as `text/markdown` (a local file is read from disk, a remote one is fetched whole like EPUB). `md.js` parses frontmatter (`title` names the page, `url` is where `M` goes back to), renders the body into one `<article class="md-doc">` full-bleed reading surface (no card, no 760px column; background covers the viewport like an ordinary page), rewrites relative links against the document address, and keeps links in the shell. A relative local image is served by `/doc/<id>/asset/<path>` from the document's own directory (image types only, canonical path confined — Chromium refuses `file:` subresources from a custom scheme); remote images load only while `reader.remoteAssets` is on.

`collect`/`kick_capture` translate a document url to its reader url before rendering, so thumbnails and the palette come from the first page or cover through the existing capture and palette code.

### Formats

PDF (pdf.js, vendored into the reader dist with its worker, cmaps and standard fonts): pages stacked vertically with aspect-ratio placeholders, canvases rendered lazily through `IntersectionObserver` at device pixel ratio, far canvases released, and the pdf.js text layer over each rendered page so selection and the existing `/` find work unchanged. Default fit width; the table of contents comes from `getOutline`. Password prompts use pdf.js's password callback. PDF JavaScript and form filling are out of scope for now.

EPUB: the spine is rendered as same-origin iframes in order, each sized to its content height after load and created lazily, inside one outer scrolling document. Relative urls in chapters resolve naturally under `skiff://reader/doc/<id>/…`. Internal anchors are intercepted and mapped back to a spine position in the outer document; external links set the top frame's location so ordinary navigation rules apply. Chapter scripts and remote assets are blocked by the document CSP above. Fixed-layout EPUB and DRM are refused with a clear message.

Markdown: frontmatter is stripped from the body; headings, paragraphs, inline marks, links and images, nested ordered and unordered lists, blockquotes, fenced code, GFM tables and rules are rendered with the same shapes the exporter writes (ADR-0008), so an export round-trips into what the page looked like. Headings become the outline nested by level: `toc` lists them, `[`/`]` step between headings, and a bookmark nests its path by heading level. Same-document `#anchor` links scroll to the heading; relative links and images resolve against the document address.

### Reading model

One continuous scrolling document per book, not pagination. That is the model `scroll.js` already drives: half-page, page, line and column moves, `g`/`G`, the scrollbar percentage, page-break markers, and `/` find all work without a second UI. A paginated mode is a separate later option, not a variant of this one.

### Reading position

`PageStateBlob` grows a v5 layout carrying `progress` (a compact locator: `pdf:<page>:<fraction>`, `epub:<spine>:<fraction>` or `md:<heading>:<fraction>`, `md:0` meaning a fraction of the document) and a percentage, and a new write verb `/set_progress {page_id, locator}` stores it (the reader page writes it debounced). For a document the book's root row holds the shared reading position; its view rows read it from there on open, so reopening a book or restoring a session scrolls back to where reading stopped. `/page_get` and delta rows carry it; an EPUB restore lays out the earlier chapters synchronously to get their heights before scrolling. Older binaries read a v5 blob as no state, which the prototype policy accepts.

### Reader settings

`reader { }` in config carries `fontSize` (EPUB and Markdown default base text size; a profile's `font_size` overrides it for Markdown), `lineWidth` (EPUB chapter width; Markdown is full-bleed), `theme` (`auto` follows the system colour scheme, or `dark`/`light`), `zoom` (initial PDF page zoom / EPUB and Markdown text scale; `=` `-` `_` change it live) and `remoteAssets` (off keeps the EPUB CSP at `default-src 'self' data: blob:` and Markdown images local, on allows `https:`/`http:` images, fonts and styles while `script-src 'none'` stays). The shell reads the merged config from `/config` at boot and applies colours/width/font inside the outer document and into each chapter document; the browser process caches `readerRemoteAssets` beside the rail geometry so the zip response's CSP header can honour it without a round trip.

### Page profiles

`reader { }` stays the PDF/EPUB shell config; Markdown format is per-page-profile rows (ns 19, `Profile`, `/profile_list|set|delete`). A profile carries the shared rule condition (`domain`, optional `selector`/`text`) plus `theme`, `style` and `font_size` (0 = inherit `reader.fontSize`). `md.js` owns the rendered DOM and selects the matching enabled profile in-page (no injection): suffix and regex rules beat wildcard, the longest host suffix wins, ties go to the later row; selector/text are evaluated against the rendered article. Built-in themes: `anthropic` (default warm beige eye-care palette), `gruvbox-light`, `gruvbox-dark`, `flexoki-light`, `github-light`, `solarized-light`, `tokyo-night`, `dracula`; styles: `web` (default full-bleed sans), `serif`, `compact`, `mono`. The Markdown surface is full-bleed with no card or line-width cap; only the PDF/EPUB shell keeps `reader { lineWidth }`. A translucent gear floats at the reader's top-left and reveals the format menu on hover/focus; changing theme/style/size applies immediately and saves through `/profile_set` to the active profile (or creates `default` with `domain "*"`). The console's `modifier` surface lists profiles below the modifiers in its "页面级配置 · page profiles" section, where rule rows and defaults are edited. `/config_export` / `/config_import` carry `profile { }` blocks.

### Index row icons

A book is still a page row, so the index row's state-slot icon carries the format: an ordinary page keeps
the current 16×16 hollow square (main) and four corners with the sidecar digit (stroke 1). EPUB and Markdown draw the
same square and four corners with a thicker stroke, still hollow; PDF draws them solid (filled, a little
thicker). Closed rows stay X and pinned rows keep their centre dot. The kind is read the same way the reader
route reads it: `.pdf`/`.epub`/`.md` on the row's url.

### Keys

The pre-key table already owns every letter, so reader operations are keymap actions that call a page hook: `Action::Reader(op)` runs `window.__skiff_reader(op)`. `t` (free since sidecar went away) opens the table of contents as the omnibar prefilled `toc` — the reader registers a `toc` command in the existing command engine, so typing narrows chapters or pages and Enter jumps. `[` and `]` step to the previous and next chapter (PDF: page; Markdown: heading); `=` and `-` zoom in and out and `_` resets to fit. `0` cannot be bound: digits are the window-instance prefix consumed before the action table. All of these enter `skiff-keys::DEFAULTS`, `app::shortcut`, the `/keymap` surface and `tests/keys.rs` together.

### Existing page scripts

The reader page is a normal page to the status bar, rail, scrollbar, find and hints, with two checks narrowed: `statusbar.js` mounts its compact console bar only on `skiff://panel` (not on every `skiff:` page), and `scroll.js::scroller()` returns `main.tree` only on the console, so a reader page scrolls the document. `/page_self` already answers by pane, so the full status bar's mark, pin, rank, tag and comment controls work on a book row. `find.js` and `hint.js` descend into same-origin iframes for EPUB chapters, with rects offset by the frame's box. `markdown.js` on the reader host asks `window.__skiff_book_markdown()` instead of walking the shell DOM: PDF exports every page's text rows, EPUB walks the spine chapters (fetching each XHTML) and converts headings, paragraphs, lists, blockquotes and code with outline chapter titles; Markdown returns its source body; the document URL and title (not `skiff://reader`) go to `/export_md`. `M` (`openSource`) on a Markdown document goes back to the frontmatter's `url`; the hook lives in `md.js`. `read --raw <pdf>` marks the url fragment with `skiff-raw`; `is_document_url` ignores marked urls so Chromium's own PDF viewer loads for forms/JS.

## Consequences

The reader is another skiff page, not another application: one window model, one store, one chrome contract. PDF and EPUB share the document-handler and CSP boundary, so an untrusted book is bytes behind `skiff://reader/doc/` with scripts off, not a document in a privileged context. The browser process grows a scheme route, a document registry, a remote-fetch path and the PDF/EPUB reading logic in JS, and the binary grows pdf.js and the reader bundle.

Costs: remote fetches must go through CEF's URLRequest (the crate's bindings cover it, but no existing call site does); pdf.js's worker under a custom scheme needs verifying and may need a blob worker fallback; the three `http*` session-hold filters and two `skiff:` checks must change in the same pass as the interception, or local books and reader chrome break in ways that look like unrelated bugs; `t`, `[`/`]`, `=`/`-`/`_` become global bindings whose page hook is a no-op on ordinary pages.

## Phases

1. PDF end to end: scheme host routing, document handler (local disk with Range, remote via URLRequest), identity interception and the `file://` session-hold filters, reader shell, vendored pdf.js (continuous scroll, lazy canvases, text layer, TOC, password prompt), chapter rows from the outline or flat page numbers and the bookmark control, main-entry pin normalisation, `/set_progress`, the reader keys, the status bar/scroll check narrowing, capture/thumbnail translation. Acceptance: a real window opens a local and a remote PDF; `d`/`j`/`G`/`/`/`t` work; closing and reopening or restarting restores the position; the row carries title, tags, rank and comment.
2. EPUB: zip entry serving with CSP, container/OPF/NCX parsing, spine iframes with height sizing and lazy load, internal and external links, bookmark rows nested by the outline hierarchy, `find.js`/`hint.js` iframe descent.
3. Polish: `reader { }` config group (font size, line width, theme, zoom, remote-asset switch), book markdown export and `m`, remote PDF Range streaming, a `read --raw` escape hatch to Chromium's own PDF viewer for forms/JS, fixed-layout EPUB or explicit refusal.
