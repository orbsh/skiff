# skiff storage schema (okm on fjall)

The layout contract for `crates/skiff-store`: one fjall store accessed through okm typed derives
(`#[derive(DocumentEncode)]` + `Collection`). Copied from mudra's `docs/SCHEMA.md`; the differences are
skiff's single-writer daemon, the retired epoch, and the session slot. Where the two disagree, this
file and `crates/skiff-store` win.

Design premises (locked in `docs/mudra/ADR-rust-fullstack.md`, not reopened here):

- Static typed derives only — no `okm-dynamic`.
- One engine (`fjall`), one store handle. `skiffd run` is the **only writer**: the browser process and
  the CLI reach it over `$XDG_RUNTIME_DIR/skiffd.sock` (ADR-0002), so no second process can open the
  store and the single-writer rule is structural.
- Schema change = delete the store and rebuild (prototype policy); data moves by `/export` →
  `/import` of the history NDJSON interchange, not by in-place conversion.
- Key discipline: fixed-width binary segments, no separators.
- Every key starts with the table's two-byte ns header, and the high bit of its first byte is the
  **generation** — the parity of the table's declared layout version (okm ADR-0075 §2). skiff declares
  no version, so it rides okm's default (`1`) and the header reads `[0x80, ns]`. A version bump moves
  every key of a table and is a store rebuild, not an in-place edit; the hex-lock tests pin both the
  version and the header bytes so a bump cannot land by accident.

## Collections

Namespaces are assigned in declaration order.

### Tag (ns 1)

- key: `id: u32` BE (auto-increment via the `tag_id` counter below).
- payload: `parent_id: i32` (`-1` = root sentinel), `name`, `alias`, flags `isolated` / `required` /
  `hidden` / `deleted`, `rank`, `note`.
- access methods: `by_parent { fields(parent_id) }` (tree drilling) and `by_name` func index on
  `name` (bare-name addressing — `/tags` and `/tag` address nodes by bare name, not path).
- No covering (`includes`) anywhere: fetch-back after a prefix-converged scan is the cheap operation.

### Page (ns 2)

- key: `id: u64` BE (auto-increment via the `page_id` counter).
- payload: `instance_id`, `target_id` (CEF browser identifier string, `w<id>`), `url`, `title`,
  `position`, `opened_at`, `closed_at`, `deleted_at` (soft delete: only closed pages may be deleted),
  `parent_id` (opener page, `0` = none).
- access methods:
  - `by_instance { fields(instance_id) }` — list all pages of a context.
  - `by_parent { fields(parent_id) }` — subtree sorting query.
  - `by_target` func index on `target_id` — reverse lookup for `focus_page` / `reopen` and a
    window's path from its browser id; the URL fallback stays a fallback.
  - addressing-text lookup (`pages_by_fragment`): substring containment of the query's tokens in the
    scheme-stripped lowercased address plus the lowercase title, scored by BM25 over the corpus's
    own statistics. No text index is declared (`by_text` was dropped; recall is containment, so
    posting lists had nothing to prune). Slots are declaration order (okm ADR-0005); the retired
    slot's entries stay as dead bytes, and re-seeding the store reclaims them.
- `upsert_target`'s identity order keeps (instance, target) unique without a DB constraint: one
  writer, and a row is never inserted for a target that already has one.
- `last_open` is the newest instant in the page state's `opens` list (ns 12), not a Page column.

### page_tag (ns 3)

A relation table, not a junction (okm ADR-0051). The pair IS the key — `{ page: u64, tag: u32 }`,
12 B, `page` first — and the row carries no payload: a link exists, or it does not. Cross-tree
multi-select = multiple rows; within-tree single-select is an app-layer constraint.

- **page → tags**: prefix read on the key (`page` leads): `[ns 3][slot 0][page][tag…]` — tag ids come
  out of the key tail, nothing is fetched.
- **tag → pages**: the declared lead face `by_tag` (okm ADR-0054), whose segment is the key's own
  `tag` bytes, so `tag` is never copied into a payload column and cannot disagree with the key.

`put` is idempotent (the pair is the key) and `purge` removes exactly that one row.

### Instance (ns 4)

- key: `id: u32` (auto-increment via the `instance_id` counter).
- payload: `profile` (situation leaf name), `port`, `pid`, `running` (u8 0/1), `proxy` (a record of
  the launch, nothing reads it back), `extensions` (legacy snapshot, unused).
- access method: `by_profile` func index on `profile`; `instance_for_context` takes the latest row by
  id. In skiff the window process speaks for one profile (`inbox`), so the table is mostly
  compatibility with copied data.

### SiteWidth (ns 5)

- key: `id: u32` (auto-increment via the `site_width_id` counter).
- payload: `site`, `proportion` (Quant<4>, 0..1).
- access method: `by_site` func index on `site`. The variable-length `site` is deliberately not key
  material (fixed-width discipline; hashing it into the key would make the key a query dimension
  instead of an identity).

### State (ns 6)

- key: fixed `u8` slot from a closed enum; value: raw payload for the slot. No indexes.
- slots:
  - `current_context` / `walker_mode` / `op_mod` / `sort` / `dev_mode` — copied state keys.
  - `epoch: u64` (slot 6) — **retired** 2026-12-14: skiff is single-process, the writer is the
    notifier, and `take_touched` pushes minimal deltas instead. Slot kept reserved (ids are
    append-only).
  - `page_id` / `tag_id` / `instance_id` / `site_width_id` / `panel_pid` / `history_id` / `event_id`
    / `hook_id` / `ad_rule_id` / `extract_rule_id` / `setting_id` — per-table auto-increment counters
    (u64), and `panel_pid` from the copied layout.
  - `session` (slot 18) — the pages the browser process says are on screen:
    `{"pages":[{"id","url","title"}…]}`. Written by `/session_hold`, read by `/session` alone. A state
    slot and not a column because the fact is about the session: closing a window closes every row it
    held, and the set of pages that was open is what the next start restores.

### History (ns 7)

- key: `id: u64` (auto-increment via the `history_id` counter).
- payload: `url`, `title`, `visits` (u64), `last_at`.
- access method: `by_url` func index over the full url (variable length, never key materialized):
  the write path finds the row to bump by exact url without a full scan. The ranked read declares no
  index and cannot have one — see below.
- **the index is a prefix scan, so the write path must compare url text**: a lookup for `https://x/`
  also returns every longer url that starts with it, in key order — taking the first hit folds
  unrelated addresses into one row. Both writers (`history_bump`, `history_absorb`) filter on
  `row.url == url`. At import scale the unfiltered version merged 6,314 of 60,122 rows into their
  prefixes; `tests/history_test.rs` is the regression gate.
- bulk write: `history_absorb` folds an interchange record (RFC 3339 UTC NDJSON; `/export` and
  `/import` are the verbs) taking `max()` of counter and timestamp, so re-importing a file is
  idempotent and a stale file cannot walk a live row backwards. The live open path uses
  `history_bump` (increment).
- semantics: one row per opened address. The title label is refreshed at open time from the page
  row; nothing outside the open paths ever writes History.
- consumption: `history_search` — the address bar's layered ranking, strongest layer first:
  0. a host label IS the query (`sap` → `sap.xinminghui.com`, `news` → `news.ycombinator.com`);
  1. the site's name starts like the query (a prefix of the registrable host label, or for a
     two/three-letter query its letters in order: `gh` → `github`);
  2. a subdomain's name starts like it (`news.ycombinator.com`);
  3. the addressing text's BM25 — the query's tokens contained in the scheme-stripped address or the
     title; BM25 decides membership, not order;
  4. subsequence similarity (`sim_score`) over the same two halves (`ghb` → `github`).
  The name is the label left of the suffix's last label (`gitea.s` → gitea; compound `.com.cn` /
  `.co.uk` keeps two suffix labels). A port is not part of the name; a path is compared by segment
  count. Inside 0-2 the busiest unit opens first (host when the query named a subdomain, site when it
  named the site), then the unit's root, then opens. Inside 3/4: visits, recency, shorter address.
  Visits and recency never put a row into the list; they order it. Recall is one pass over every row
  and that pass is also the census (N, df, avgdl) — the pass needs no index to prune it (a
  subsequence is not a substring of anything, so no index can answer "ghb"). The pass runs over a
  resident corpus (`HistoryIndex`), not the table: every row with its addressing text folded once,
  kept in step by the two write paths, built on the first read. 128-bit char masks and an
  ASCII-fast path carry the cost; the token half hands back at most `LEG_DEPTH` (1024) rows. The
  empty query answers the most recently opened rows, newest first, from a bounded heap.
  A row no layer claims never appears for a non-empty query however often it was opened.

### Event (ns 8)

- key: `id: u64` (auto-increment via the `event_id` counter).
- payload: `kind` (free literal string, `mudra:` prefix from copied data), `args` (self-describing
  JSON snapshot; consumers never call back to interpret an event), `at` (u64 wall-clock millis,
  caller-supplied like every lifecycle timestamp).
- access method: none — the replay path (`events_since`) is a primary-order cursor scan; nothing else
  reads this collection (no secondary index).
- semantics: the append-only observe plane. Emission is orchestrated in lifecycle transitions
  (`page_open` on Insert/Revive/URL-changed Refresh, `page_close` on close paths, `tag_set` with the
  FULL post-change id set — reconstruction from one row, never a delta). Retention/compaction
  deferred until a measured need; ids never reused, monotone by construction.
- consumption: `/events {cursor, limit}` — read-only replay; the consumer owns its checkpoint
  (`head` = the counter, `{tail: N}` anchors the same read at the newest N rows, id ascending). The
  console's log view reads by tail.

### Hook (ns 9)

- key: `id: u64` (auto-increment via the `hook_id` counter).
- payload: `name` (the human handle AND the upsert identity), `matches` (comma-separated URL
  substrings; empty = every page; a `@match`/`@include` block inside `code` overrides it), `code` (the
  JS source), `enabled` (u8 0/1), `updated_at` (u64 millis).
- access method: `by_name` func index on `name` — `hook_set` is an upsert keyed on it; reads are full
  scans (a handful of hooks). ABSENT fields in `hook_set` keep their stored values (a code-only edit
  must not reset the scope); `code` is required on create and cannot be blanked.
- semantics: the **light-weight rule path** — page-side JS as data: no process, no pipe. The table is
  copied from mudra; skiff injects nothing from it into live pages yet (P4b), so a hook is stored and
  listed through `/hook_set` / `/hook_list` / `/hook_delete` and takes effect when the injection
  carrier lands (ADR-0004). Writing does not invalidate any view.

### AdRule (ns 10)

- key: `id: u64` (auto-increment via the `ad_rule` counter).
- payload: `filter` (a declarativeNetRequest `urlFilter` string — `||host^`, `/regex/`, or a
  `*$type` option tail), `note` (free text), `enabled` (u8 0/1), `updated_at` (u64 millis).
- access method: `by_ad_filter` func index on `filter` — the upsert identity, so adding the same
  filter twice updates the note instead of stacking a second rule; reads are full scans.
- semantics: the managed half of the ad-filter list; the hand-written half is `<config>/adblock.txt`
  (`config::adblock_filters`, one DNR `urlFilter` per line, `#` comments, absent file = none).
  Verbs: `/adblock_set` (a bare host is refused with the `||host^` spelling rather than stored as a
  rule that matches nothing), `/adblock_list` (store rows + the `file` list), `/adblock_delete`.
  Enforcement: the browser process compiles enabled store rules and the `file` list in memory at
  start (`/adblock_list`) and cancels matching requests in `OnBeforeResourceLoad`; every
  `/adblock_set`/`/adblock_delete` broadcasts `/adblock_changed` with the deduplicated effective
  list, so a new rule applies to the next request without a reload. The matcher is a
  declarativeNetRequest `urlFilter` subset (`||`, `|`, `*`, `^`, `$type` resource-type options);
  `/regex/` and options it does not understand are skipped fail-open.

### PageState (ns 12)

- key: `page: u64` (mirrors the page id).
- payload: `page`, `blob: Bytes` — a versioned layout, decoded here rather than spread across kv
  columns:  `{ ver u8 }{ flags u8 }{ aversion u8 }{ pinned u64 }{ done u64 }{ comment_len u32 }{ comment… }{ progress_len u32 }{ progress… }{ percent u8 }{ opens… }` (v5 when a reading position is present, v4 when
  a `comment` is non-empty, else v3 when `aversion > 0`, else v2 — `{ ver } { flags } { pinned } { done } { opens… }`; v1 had no
  `pinned` and still decodes; v1/v2/v3 decode `comment` as empty, v1–v4 decode `progress` as empty). `flags` packs `importance << 4 | urgency` (nibbles 0..=5); `aversion` is the
  negative rating (0..=5, v1/v2 decode as 0); `done` 0 = unread,
  non-0 = finished millis; `pinned` 0 = not pinned; `comment` is UTF-8 free text (trimmed, 64 KiB max via `/set_comment`); `progress` is a document reading locator (`pdf:<page>:<fraction>` / `epub:<spine>:<fraction>`, 256 bytes max via `/set_progress`) and `percent` 0..=100; `opens` is the list of open instants, oldest
  first (`Times<Millis>`). Writes are deliberate (`done` only by `z`/`:q`/console ⨯, never by a window
  disappearing — a closed window leaves the row unread).
- Why one column for the marks: okm refuses an unknown field shape without a schema bump, and the
  layout version byte inside the blob lets a reader refuse what it does not know.

### Setting (ns 14)

- key: `id: u64` (auto-increment via the `setting_id` counter); upsert identity is `key` (`by_key`
  func index).
- payload: `key` (the flat name: `hintOpacity`, `seqTimeout`, `statusBg`), `value` (text; the key
  carries the type via `config::kind_of`, so no second column can disagree), `updated_at`.
- semantics: the dynamic half of `config.kdl` — a key that decides how the bar, hints, command panel,
  scroll and progress line look is read on every `/config` sync, so the store holds the override and
  `/config` folds store ← file layers. A table rather than one JSON blob: the console saves one key at
  a time, and a blob would make each save a read-modify-write of the whole set. Verbs: `/setting_set`,
  `/setting_reset` (by group or key), `/setting_ls`. A key that decides a launch (proxy, server,
  guests, extraction rules) stays in the file and never enters this table.

### ExtractRule (ns 15)
- key: `id: u64` (auto-increment via the `extract_rule_id` counter); upsert identity is `key`
  (`by_key` func index).
- payload: `key` (`tpl:<name>` or `site:<host>`), `template`, `content`, `drop`, `min_width`,
  `images`, `links`, `meta`, `h1`, `filename`, `enabled`, `updated_at`.
- semantics: the table a page's extraction rule comes from — one collection, two kinds of row.
  `tpl:<name>` is an extraction rule; `site:<host>` binds a host to a template and may override any
  of the other fields in place. Empty text and zero numbers mean "not set here", so a site row
  changes one thing without repeating the rest. It is in the store rather than `config.kdl` for the
  same reason as AdRule: a table a person edits belongs where the console can edit it; the file is
  for what NixOS has to own. Merge order is file first, store second.
- It was briefly `ExportRule` at ns 13 under a name that said "export" about extraction; a renamed
  table is a different declaration and would refuse to open the old namespace. ns 13 never held a
  row, so the move was cheap. ns 11 is also a retired hole (an earlier build stamped it under a
  different key declaration); never declare a new table there without checking the declaration.

### Feed (ns 16)
- key: `page: u64` — the id of the page row that is the feed's source. The source is an ordinary
  Page row (tag forest, rank, comments, pin, close/delete work unchanged); this table only marks it
  as a feed and stores what fetching needs.
- payload: `url`, `site_url`, `etag`, `last_modified`, `fetched_at`, `last_error`.
- semantics: no column was added to Page, so an existing store opens unchanged and the `kind` the
  console filters on is derived, not stored: a row is `rss` only when its own id is a key in this
  table, otherwise `web`; the console still classifies PDF/EPUB by url suffix. Entries are not page
  rows (see FeedContent); opening an entry in a new page creates a normal `web` child Page row via
  the ordinary opener (`parent_id` backfilled from the feed tab). No delete primitive exists in the
  store, so a removed feed row is soft-deleted like any other page and leaves its `Feed` row behind;
  the periodic refresh skips a deleted source. `fetched_at` is the last attempt (also updated on
  failure, with `last_error`), so a failing feed is retried at the 30-minute cadence rather than
  every tick.

### FeedContent (ns 17)
- key: `page: u64` — the feed source page id.
- payload: `json` — one JSON array of `{title, link, summary, content, published}` for the current
  entries (latest 100 unique links, source url excluded; RSS `description`, Atom `summary`,
  `content:encoded`/Atom `content`, and `pubDate`/`published`/`updated` are captured by the parser).
- semantics: replaced on refresh, read by `/feed_view` for the two-column `skiff://feed/` shell and
  counted by `/feed_list`. One JSON column keeps the schema fixed while entry fields evolve. Entries
  are feed content, not Page rows: only an entry opened in a page becomes a child row.

## Push and deltas (what replaced the epoch)

Writes mark the rows they touch in `SkiffStore::touched`; `take_touched` hands the daemon the page and
tag ids a write changed. `skiffd/src/delta.rs` shapes them into the `/ctx_pages` and `/forest` shapes
and pushes one `/delta` frame down every console window's lease — whoever wrote (console via CEF IPC,
CLI over the socket, the browser process reporting its own pages). The console patches rows by id
instead of re-reading either list; config writes push `/config_changed` the same way. Nothing polls an
epoch: there is one writer and it is the notifier.

## Wire notes

- The CLI and the browser process speak one line of JSON out, one line back, over
  `$XDG_RUNTIME_DIR/skiffd.sock` (skiff-ipc). The console does not use a socket at all: its
  `__skiff_invoke` posts a CEF process message to the browser process, which calls the same verb
  dispatcher in-process and resolves the promise with `__skiff_resolve`.
- The optional loopback listener (`server { port N }`, default 8899; `"off"` closes it) serves the
  same handler table over HTTP/JSON: `POST /<verb>` with a JSON object body, `GET /config` and
  `GET /status`, and `GET /events` upgraded to a WebSocket that follows new event-log rows
  (`{"type":"events","events":[…],"head":N}`; `?since=N` starts from an earlier cursor, otherwise
  the current head). Same verbs, same payloads, one dispatch; it is never on the daemon's critical
  path (an occupied port only logs `http: disabled`).
- `/before_navigate {url, ctx?}` is the one request both carriers answer before locking the verb
  dispatcher, because the 200 ms extension verdict may be running a guest that calls a verb back
  through `host:invoke`. It answers `{ok, verdict: "allow"|"deny"|"redirect", url, to?, by?}` and
  fails open when no host is installed.
- The console never speaks okm's byte layer; it reads shapes the daemon answers (`/forest`,
  `/ctx_pages`, `/config`, …) and treats namespace ids and key layouts as this document defines them.
