# ADR-0013 — Feeds as page rows (seamless mode)

Date: 2026-12-19  Status: **Accepted** — RSS/Atom subscriptions implemented.

## Context

A feed reader is another application with its own database, its own unread model and its own list.
Skiff already has the place where a link lives: a page row in the tag forest, with rank, comments,
pin, tags, the index and the key table. A feed is not a different kind of object from a page; it is
a source that produces pages over time.

The same question was asked for PDF and EPUB (ADR-0012): a document is opened in the same window
with the same keys and the same store row instead of being handed to an external app. The user's
name for that stance is **seamless mode** — the web, documents and feeds share one surface.

## Decision

1. **Source is a page row.** `/feed_add { url }` fetches the url first, then creates an ordinary
   page row (closed, no target, title = feed title) and a `Feed` row keyed by that page id (ns 16).
   The row keeps every page affordance: tags, rank, comments, pin, filter, delete.
2. **Entries are child rows.** Each entry link becomes a child page row (`parent_id` = source,
   `parent_once`). A refresh reuses existing children by url and creates only new links; duplicate
   links in one feed are collapsed. The last `FEED_MAX_ENTRIES = 100` entries of the feed are kept.
   No delete API exists in the store, so old entries are not removed by a refresh; they remain
   ordinary rows (a feed subscription adds rows, it does not own or garbage-collect them).
3. **`kind` is derived.** Page has no new column. The daemon answers `"kind": "rss"` on `/ctx_pages`,
   `/page_get` and `/delta` rows when the row is a `Feed` key or its parent is; otherwise `"web"`.
   The console's existing PDF/EPUB suffix classification takes precedence for those formats. The
   index type filter (all / web / rss / ebook) therefore works without a migration.
4. **Fetching is the daemon's job.** `skiffd/src/rss.rs` uses `ureq 3` (rustls) with the configured
   browser proxy (`SKIFF_PROXY` or `browserProxy`), a 20 s timeout, an 8 MiB body cap, conditional
   GET (`If-None-Match` / `If-Modified-Since` from the `Feed` row), and parses Atom, RSS 2.0 and RSS
   1.0/RDF with `quick-xml`. `Pac`/auto proxy is not applied to feed fetch; `SKIFF_PROXY` and
   `browserProxy` are.
5. **Cadence and semantics.** Adding a feed fetches once synchronously and returns the created/reused
   counts. `/feed_refresh { page_id? }` forces one feed or all feeds; a daemon thread checks every
   minute and refreshes feeds whose last attempt (`fetched_at`, also updated on failure) is older
   than 30 minutes, then pushes one delta. Entries are ordinary closed rows; "read" is the page's
   own open state — there is no separate unread counter and no forced marking of the source row on
   refresh. `last_error` records the latest fetch error on the source's `Feed` row and is shown by
   `/feed_list`.
6. **Interface.** Verbs `/feed_add`, `/feed_refresh`, `/feed_list`; omnibar command `feed <url>`
   (25 s budget for the synchronous fetch); index row icon is the page square/corners with slightly
   larger rounded corners (`rx 2.2` main, rounded corners in sidecar four-corner form), per the
   earlier icon ruling. RSS/Atom links discovered while browsing are not auto-subscribed; adding a
   feed is an explicit command.

## Consequences

- An existing store opens unchanged; no Page migration. Feed metadata is one small extra table.
- A feed source and its entries are indistinguishable from pages to every other verb (tag, rank,
  pin, filter, delete, export). Export includes them as ordinary rows; import does not recreate the
  `Feed` row, so an imported feed source remains a plain page until `/feed_add` is called again.
- Removing a subscription is soft-deleting the source page; its `Feed` row stays and is skipped by
  the tick. There is no row deletion in the store yet, so feed history accumulates.
- Fetch is synchronous inside the verbs mutex; a slow or hanging feed blocks other verbs for up to
  20 s during its request. At the current single-user scale this is accepted and can be moved to a
  worker channel later without changing the verb contract.
