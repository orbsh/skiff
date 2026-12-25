# skiff storage schema (okm on fjall)

The layout contract for `crates/skiff-store`: one fjall store accessed through okm typed derives
(`#[derive(DocumentEncode)]` + `Collection`). Copied from mudra's `docs/SCHEMA.md`; the differences are
skiff's single-writer daemon, the retired epoch, the session slot, and the dropped History table. Where the two disagree, this
file and `crates/skiff-store` win.

Design premises (locked in `docs/mudra/ADR-rust-fullstack.md`, not reopened here):

- Static typed derives only — no `okm-dynamic`.
- One engine (`fjall`), one store handle. `skiffd run` is the **only writer**: the browser process and
  the CLI reach it over `$XDG_RUNTIME_DIR/skiffd.sock` (ADR-0002), so no second process can open the
  store and the single-writer rule is structural.
- Schema change = delete the store and rebuild (prototype policy), not by in-place conversion.
- Key discipline: fixed-width binary segments, no separators.
- Every key starts with the table's two-byte ns header, and the high bit of its first byte is the
  **generation** — the parity of the table's declared layout version (okm ADR-0075 §2). skiff declares
  no version, so it rides okm's default (`1`) and the header reads `[0x80, ns]`. A version bump moves
  every key of a table and is a store rebuild, not an in-place edit; the hex-lock tests pin both the
  version and the header bytes so a bump cannot land by accident.

## Modeling conventions

Rules a new table or a schema edit follows — the practice the Collections below already keep, stated once so a new one does not have to infer it from examples.

- **Namespaces are append-only.** A new table takes the next free ns in declaration order; a retired ns stays a hole and is never reused for another declaration (7 History, 11 an early build's hole, 13 ExportRule before it moved to 15). A rename is a new declaration and refuses the old namespace; it opens only because the old namespace never held a row.
- **Keys carry identity; rows carry dimensions.** Key segments are fixed width, big-endian, no separators, usually a surrogate id dispensed by a State counter (ids are append-only, never reused). A business dimension is a payload column with a declared face, never key material: a variable-width `site` is indexed rather than keyed (`SiteWidth`). A relation table keys the pair itself (`page_tag`) and reads the reverse direction through a lead face over the same bytes (okm ADR-0051/0054).
- **Field types come from okm's declared whitelist.** There is no `bool` and no payload `Option`: flags are `u8` 0/1 and an absent timestamp is the `0` sentinel. The vocabulary and its wire are okm's (okm MODELING, "Payload field types and wrappers"); skiff only picks from it and adds no type of its own.
- **Evolution inside a fixed shape.** Adding a field to an existing table appends it with a default or the zero sentinel so old rows decode; when a record changes shape faster than its table does, it is one versioned `Bytes` blob whose first byte is the version (`PageStateBlob` v1–v5) — a reader refuses what it does not know, old versions keep decoding, and the table schema stays put.
- **A side record is a side table, never a second slot.** Per-page marks, comments and reading progress live in `PageState` (ns 12) keyed by the page id rather than a second slot on `Page`; splitting one document across slots is rejected (okm ADR-0093).
- **One face per reader, and faces are append-only.** No covering (`includes`): fetch-back after a prefix scan is the cheap operation. Removing a face leaves its entries as dead bytes until `/compact`; adding one is healed on open (`faces_status` / `rebuild_faces(512)`), so a new index is one declaration plus the open-time rebuild, not a store wipe.
- **Removing a table is a retirement, not a hole repair.** Export what has value first (History → `history.parquet`), purge the rows, leave the ns and its counter slot retired, and record it in place above.
- **One writer.** `skiffd run` owns the store and every other process reaches it over the socket, so no row has two writers and no constraint has to live in the database.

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
  - `by_url` func index on the base url (`url` without `#fragment`) — the URL identity lookup for
    the save door (`collect_page`), the open door (`/page_for_url`), a navigation landing
    (`/page_open`) and the reader's root (`doc_root_by_url`).
  - title lookup (`pages_by_title`): every whitespace-separated query token must be contained in the
    lowercased title; the address is not searched. No text index is declared (`by_text` was dropped;
    recall is containment, so posting lists had nothing to prune). Slots are declaration order (okm
    ADR-0005); the retired slot's entries stay as dead bytes, and re-seeding the store reclaims them.
- **Page URL identity.** A page's url is identified by its base url: a `#fragment` is a position
  inside the same document, not another page. In a context (instance) one url is one row, whatever
  its pin: `page_by_url` is the one lookup and every door resolves through it — `collect_page`
  (save) returns the existing row's id instead of adding another, the open door resolves a link
  through it (`/page_for_url`) before minting a row, and a navigation landing (`/page_open`) takes
  over a closed identity row (the tab's previous row closes) instead of overwriting its way into a
  duplicate. A live row answers first (its tab is focused), else the newest closed id (revived
  under its own id). Soft-deleted rows never answer (re-ingesting a deleted url is a new intent)
  and another context's rows never answer. Document urls (`.pdf` / `.epub` / `.md`,
  `is_document_url`) answer their root row (`doc_root_by_url`): the root is the identity row, view
  rows are panes and chapter rows outline entries (ADR-0012). Rows that navigated in place can
  leave their old `by_url` entry behind, so the scan filters on the row's own
  `url_base(&p.url) == base`; the index probe alone is never trusted.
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
  - `history_id` (slot 12) — **retired** 2026-12-22 with the History table (see ns 7); slot kept
    reserved (ids are append-only).
  - `page_id` / `tag_id` / `instance_id` / `site_width_id` / `panel_pid` / `event_id`
    / `hook_id` (ns 9 modifiers) / `ad_rule_id` / `extension_id` / `profile_id` / `proxy_id` / `extract_rule_id` / `extract_hook_id` / `setting_id` — per-table auto-increment counters
    (u64), and `panel_pid` from the copied layout.
  - `session` (slot 18) — the pages the browser process says are on screen:
    `{"pages":[{"id","url","title"}…]}`. Written by `/session_hold`, read by `/session` alone. A state
    slot and not a column because the fact is about the session: closing a window closes every row it
    held, and the set of pages that was open is what the next start restores.

### History (ns 7) — retired

Dropped 2026-12-22. The address bar searches Page titles (`pages_by_title`); the History rows — one per
opened url, copied from mudra — had no reader left. The rows, the `by_url` index and the table's
declaration were removed from the code, and the ns stays retired (not reused for another table).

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

### Modifier (ns 9)

- key: `id: u64` (auto-increment via the `hook_id` counter — the counter is kept from the old name).
- payload: `name` (the human handle AND the upsert identity), `matches` (the shared rule condition as
  a JSON object `{domain, selector, text}`, see below), `code` (the JS source), `enabled` (u8 0/1),
  `updated_at` (u64 millis).
- rule condition (shared with Extension hooks, `skiffd::rules::MatchRule`): `domain` empty or `*` =
  every site; a host suffix (`example.com` matches the host and subdomains); or `/regex/` matched
  against the host. `selector` is an optional CSS selector: alone it requires the node to exist.
  `text` is an optional literal substring or `/regex/`; without a selector it matches page text,
  with a selector it matches that node's text. No content fields means no DOM lookup at all; a
  configured condition whose node is absent does not match.
- access method: `by_name` func index on `name` — `/modifier_set` is an upsert keyed on it; reads are
  full scans (a handful of rows). ABSENT fields in `/modifier_set` keep their stored values (a
  code-only edit must not reset the rule); `code` is required on create and cannot be blanked.
- semantics: the **light-weight rule path** — page-side JS as data (修改器), no process, no pipe.
  Verbs: `/modifier_set` / `/modifier_list` / `/modifier_delete`. The injection carrier itself is
  still P4b; rows are stored and listed, and take effect when the injector lands (ADR-0004).

### Extension hook (ns 18)

- key: `id: u64` (auto-increment via the `extension_id` counter).
- payload: `name` (handle + upsert identity), `cmd` (stdio induction guest path; empty for HTTP),
  `url` + `on` (comma-separated event kinds for a loopback HTTP endpoint), `idle_ttl` (seconds; 0 =
  never reap), `resident` (u8 0/1), `enabled` (u8 0/1), `condition` (the same `{domain, selector,
  text}` JSON as Modifier), `updated_at`.
- access method: `by_name` func index on `name`; verbs `/hook_set` / `/hook_list` / `/hook_delete`,
  edited by the console's `hook` surface. This is the old `extensions { }` block of `config.kdl`,
  moved into the store; the host reads the enabled rows at start and on a 500 ms reload tick (a guest
  whose declaration disappears/changes ends its session). The daemon evaluates the domain half of
  `condition` when delivering events (an event with no URL fails open); the content half needs page
  DOM and belongs to the page-side consumer.

### Profile (ns 19)

- key: `id: u64` (auto-increment via the `profile_id` counter).
- payload: `name` (handle + upsert identity), `matches` (the shared rule condition JSON
  `{domain, selector, text, margin?, generate_md?}`: `margin` is the left/right page margin in px
  (0 = built-in small gutter) and `generate_md` (bool) says whether a matching page's capture
  writes `pages/<id>/index.md`; absent keys default to 0/false so old rows need no layout cutover),
  `theme` (palette preset), `style` (typography preset), `font_size` (px; 0 = inherit the
  `reader.fontSize` setting), `enabled` (u8 0/1), `updated_at`.
- access method: `by_name` func index on `name`; verbs `/profile_set` / `/profile_list` /
  `/profile_delete`, edited by the console's own `profile` surface (immediately after `modifier`);
  `/config_export` / `/config_import` include `profile { }` blocks.
- semantics: **page-level reader format rules** — the markdown reader owns its rendered DOM and
  applies the selected profile in-page, no injection. Themes (`anthropic` default warm beige,
  `gruvbox-light`, `gruvbox-dark`, `flexoki-light`, `github-light`, `solarized-light`,
  `tokyo-night`, `dracula`) and styles (`web` default full-bleed sans, `serif`, `compact`, `mono`)
  live in `reader/md.js`; `skiffd::rules::PROFILE_THEMES` / `PROFILE_STYLES` validate the names.
  Selection among enabled matching profiles: wildcard (`*`/empty) last, `/regex/` after suffix
  matches, longest host-suffix wins; ties go to the later row. Selector/text conditions are
  evaluated against the rendered markdown article; an absent selector or failed text does not
  match. No profiles at all = built-in Anthropic beige + web style. The top-left gear in the reader
  edits the active profile (or creates `default` with `domain "*"` when none matched), saving
  through `/profile_set`; the console editor groups theme/style/size/margin and `generate_md` under
  a **Markdown** group. Markdown capture is gated page-side by the same profile matching: default is
  no `index.md`; one-shot seeded defaults enable it for `mp.weixin.qq.com` (`wechat`) and pages with
  an `article:not(.md-doc)` node (`blog`), both ordinary editable/deletable rows. The gear menu
  also edits `margin`.

### ProxyRule (ns 20)

- key: `id: u64` (auto-increment via the `proxy_id` counter).
- payload: `name` (handle + upsert identity), `domain` (`*`/empty = all, host suffix like
  `example.com`, or `/regex/`), `proxy` (`host:port` or `http://`/`https://`/`socks4://`/`socks5://`
  + `host:port`), `enabled` (u8 0/1), `updated_at`.
- access method: `by_name` func index on `name`; verbs `/proxy_set` / `/proxy_list` /
  `/proxy_delete`, edited by the console's `proxy` surface; `/config_export` / `/config_import`
  include `proxy { }` blocks.
- semantics: **per-domain proxy routing**. Enabled rows ride the `/config` payload as
  `proxyRules`; the browser compiles them into one PAC script (`mode: pac_script`, data URL) and
  writes the global request context's `proxy` preference, so rule edits apply without a restart.
  Specificity: host suffix (longest first) > `/regex/` > `*`; no match = DIRECT. A `*` rule routes
  all unmatched traffic to one proxy. At startup a legacy non-empty `browserProxy` setting is
  migrated once into a `*` rule named `default` and cleared, so the proxy page always shows what
  routes traffic; with no rules and no legacy setting the browser is DIRECT. `skiffd::rules::validate_proxy_domain`
  / `validate_proxy` own validation. The status bar shows a globe icon left of the scroll percentage
  whenever the current host has an effective proxy, with the proxy/rule/host in its hover title.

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
- semantics: the store's dynamic settings — every key the console edits (theme/UI, keybindings,
  proxy, search URL) is read on `/config` sync, so the store holds the override and `/config` folds
  store ← `default.kdl` ← `config.kdl`. A table rather than one JSON blob: the console saves one key
  at a time, and a blob would make each save a read-modify-write of the whole set. Verbs:
  `/setting_set`, `/setting_reset` (by group or key), `/setting_ls`. `browserProxy` has no default
  value (absent = direct) and is legacy: startup migrates it into a `*` proxy rule and clears it.
  `uiLanguage` (group `ui` — "Interface", choices `en|zh`, default `en`) selects interface text:
  the console translates through `ui/src/i18n.ts` (exact-string catalog + interpolated patterns,
  applied by `dom.ts` and remounted on change), and page chrome reads the same key from `/config`
  (status-bar comments/proxy tooltip, reader format menu, reader button hints). `/config_export` renders this table's overrides (sparse) — with the other
  config tables — as KDL; `/config_import {kdl, mode: merge|overwrite}` validates then applies it.
  Launch-time bootstrap (`paths.data`, `server.port`) stays in `config.kdl` and never enters the
  store.

### ExtractRule (ns 15)
- key: `id: u64` (auto-increment via the `extract_rule_id` counter); upsert identity is `key`
  (`by_key` func index).
- payload: `key` (`tpl:<name>`, `site:<host>` or `rule:<name>`), `template`, `content`, `drop`,
  `min_width`, `images`, `links`, `meta`, `h1`, `filename`, `enabled`, `updated_at`.
- semantics: the table a page's extraction rule comes from — one collection. `tpl:<name>` is an
  extraction rule; `site:<host>` binds a host to a template and may override any of the other
  fields in place; `rule:<name>` is a general pipeline rule (its legacy fields stay empty). Empty
  text and zero numbers mean "not set here", so a site row changes one thing without repeating the
  rest. It is in the store rather than `config.kdl` for the same reason as AdRule: a table a person
  edits belongs where the console can edit it; the file is for what NixOS has to own. Merge order is
  file first, store second. Legacy fields merge into one flat `rules` object for the base pipeline;
  hooks live in `ExtractHook` (ns 21) and are ordered into the `pipeline` list (`tpl`/`site` rows in
  host suffix order, then matching `rule:` rows broadest host first) and run in the page per
  ADR-0014. ns 15's shape did not change — okm treats a field addition as a new layout generation,
  so the pipeline half is a side table (okm ADR-0093's side-record rule).
- It was briefly `ExportRule` at ns 13 under a name that said "export" about extraction; a renamed
  table is a different declaration and would refuse to open the old namespace. ns 13 never held a
  row, so the move was cheap. ns 11 is also a retired hole (an earlier build stamped it under a
  different key declaration); never declare a new table there without checking the declaration.

### ExtractHook (ns 21)
- key: `id: u64` (auto-increment via the `extract_hook_id` counter); upsert identity is `key`
  (`tpl:<name>`, `site:<host>` or `rule:<name>`, matching `ExtractRule.key`).
- payload: `key`, `matcher` (JSON object of `host`/`url`/`selector`/`text` page-match conditions),
  `source` (JS function body returning `{ dom, emit, md }` hooks, ADR-0014), `enabled`, `updated_at`.
- semantics: the pipeline half of extraction rules. `rule:<name>` rows have only this row for their
  hook (their ExtractRule row carries identity/enabled and empty legacy fields); a `tpl`/`site` row
  may carry one too. `/extract_rule_set` writes both in one call; an empty source+matcher removes
  the hook. Selector/text conditions are evaluated in the page (the daemon has no DOM); host and
  url conditions are pre-filtered or evaluated there. Deleting an extraction rule removes both rows.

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

## Maintenance

- **Faces are healed on open.** Adding an `#[ok_index]` changes the declaration's face fingerprint
  (okm ADR-0048/okm ADR-0093's neighbour): rows written before it carry no entry for the new face
  until it is rebuilt. `SkiffStore::open` asks each collection for its `faces_status()` and runs
  `rebuild_faces(512)` where it is not `Match`; a matching fingerprint is one point read per table.
- **Duplicate url rows are merged at daemon startup.** The URL identity rule (`page_by_url`) is
  enforced by the doors; a store written before it can hold duplicates (the old pinned-only open
  door and tab navigation could mint them). `SkiffStore::dedupe_urls` folds each
  `(instance, base url)` group into the identity row (`page_by_url`'s choice: live row, smallest
  id, else newest closed; document roots fold as roots): tags, pin, read, comment, progress, rank
  and the open log merge, children reparent to the kept row, and the losers are soft-deleted.
  `skiffd run` calls it once before serving and `/dedupe_urls` does on demand; a captured
  `pages/<id>` directory moves to the kept row when the kept row has none.
- **Dead bytes: `/compact`.** Deletes and overwrites keep their bytes in the LSM until compaction
  runs. `/compact` (daemon side, on the one writer) runs fjall's `major_compact` and persists;
  offline maintenance opens the store and calls `SkiffStore::compact` with the daemon stopped.
  A 118 MB store left with 5,535 live keys (0.9 MB payload) behind ~243k stored entries made a
  present-key point read cost 370 µs average (p50 4 µs, p90 900 µs — a whole multi-MB unpinned L2
  index block re-read on a cache miss); after compact: one 348 KB table, get 2.2 µs, a 262-row
  page scan 363 ms → 5.6 ms.
- **Keyspace** is `skiff` — one fjall keyspace behind every collection. Its create options come
  from `okm_core::FjallStore` (okm ADR-0093): index and filter blocks are partitioned at every
  level, and fjall keeps those options per keyspace from creation time (reopening ignores new
  options), so a policy change applies only to keyspaces created after it.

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
