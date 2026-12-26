# skiff extensions — carriers, rules and hooks

An extension is a **subprocess on a pipe**: declared as a store row (the console's `hook` surface,
ns 18 — the old `config.kdl` `extensions { }` block), started on demand, never a network service. It
sees what skiff chooses to tell it (page lifecycle events, navigation verdicts) and answers in the
same frames. Copied from mudra's `docs/EXTENSIONS.md`; the browser-specific halves (Chrome
extensions, CDP injection) are removed — skiff owns the renderer (ADR-0001), and the carriers are
ADR-0004's. Where this file and an ADR disagree, the ADR wins.

**Status (2026-12-24):** the store tables, verb surface, induction child host (Stdio/Unix, 200 ms
verdict gate, ask face), the loopback HTTP listener and the HTTP notification carrier are
implemented. Extension declarations moved from `config.kdl` into the store (ns 18) and are managed
by the console's `hook` surface; the old page-script table (ns 9) is the `modifier` surface. Page
text is exported through `/exec_js` (`document.body.innerText` /
`document.documentElement.outerHTML`), which returns JSON to any external script or runner. This
document is the contract those items implement.

> **Scope.** The extension plane and its authoring contract. Window-manager integration is the `wm`
> seam (`crates/skiffd/src/wm.rs`); the collection layouts are `docs/SCHEMA.md` (ns 8 events, ns 9
> modifiers, ns 18 extension hooks, ns 10 ad rules). The design record is
> [`ADR-0004-surfaces.md`](ADR-0004-surfaces.md); the induction wire vocabulary lives in the
> induction library.

## 1. Three carriers, one vocabulary

A carrier is separated by **does it decide, in band, with a budget?** — a property of the call site,
not of the program on the other end:

- **stdio carriers (induction children)** sit on decision points: `skiff:before_navigate` gets
  `{url, ctx}` and answers allow / deny / redirect inside a **200 ms** budget; a miss, a crash or a
  timeout means *allow*. Also used for work that must finish before a page commits (a DOM rewrite, a
  fill). These are the only carriers that answer.
- **HTTP carriers** sit on notifications: `skiff:page_open`, `skiff:page_close`, `skiff:tag_set`,
  `skiff:thumbnail_ready`, `skiff:md_ready`, and any kind a guest appends with `ctx.emit`. Fire and
  forget, small bounded queue; an endpoint that fails N times is disabled with one line in the log.
  Their answers are never read. (`skiff:before_navigate` is not in the log: it is the synchronous
  stdio call below, never posted to HTTP endpoints.)
- **The store** carries standing policy: `AdRule` (ns 10), `Modifier` (ns 9) and extension-hook
  declarations (ns 18) are rows a foreign program writes without ever being on the critical path. A
  program that wants to influence decisions without waiting on itself writes rules, not questions —
  an endpoint that is down changes nothing.

One registry (ns 18 extension hooks / console `hook`), one event vocabulary, two carriers for notifications:

```
skiff:before_navigate   {url, ctx}   →  allow | deny | redirect{url}   (stdio, 200 ms; not logged)
skiff:page_open         {page_id, ctx, url, title}           notification
skiff:page_close        {page_id, ctx, url, title}           notification
skiff:tag_set           {page_id, ctx, url, tag_ids: [full set]}  notification (post-change snapshot, not a delta)
skiff:thumbnail_ready   {page_id, ctx, url, title, path, background, colors}  notification (thumbnail.webp + index.yaml on disk)
skiff:md_ready          {page_id, ctx, url, title, path, bytes, assets}       notification (index.md on disk; images backfill after)
skiff:fill_password     {url, ctx?, user_hint?}              ask; the row id is the call id
<any name>              <any JSON>                           ctx.emit from a guest: one event row (kind + args)
```

Why not collapse them into HTTP alone: an HTTP endpoint on `before_navigate` would put a foreign
program on the navigation critical path. Why not stdio alone: announcing `tag_set` would mean
spawning a process to tell someone something. Full reasoning in ADR-0004 Decision 2.

## 2. Declaring a guest

A declaration is an **Extension hook row (ns 18)**, created and edited through `/hook_set` /
`/hook_list` / `/hook_delete` (the console's `hook` surface) or imported via `/config_import`:

```
{name, cmd, url, on, idle_ttl, resident, enabled, domain, selector, text, updated_at}
```

- **stdio guest**: `cmd` is an absolute, `~/…` or relative path (`~/world/skiff/scripts/guests/bw_fill.py`),
  plus `idle_ttl` (seconds; 0 = never reap) and `resident` (start at boot, never reap).
- **HTTP notification endpoint**: `url` (loopback `http://` only; answers are never read) + `on`
  (comma-separated event kinds, required); exactly one of `cmd` or `url` is set.
- **rule condition** (same shape as a modifier): `domain` empty/`*` = all, a host suffix, or
  `/regex/`; optional `selector` (existence) and `text` (literal or `/regex/`). The daemon applies
  the domain half when delivering an event (an event without a URL fails open); the content half
  belongs to the page-side consumer.

The declaration says only **which process to run** (stdio) or **where to post** and **which kinds**
(http). What a stdio guest listens to is the script's own business: subscriptions are declared in the
script's `interface_schema` in its hello, and the host fans out **only declared kinds** — no
broadcast, no hidden dispatch. Names are free literal strings; this is a static declaration, not a
capability negotiation. An HTTP endpoint has no hello, so its `on` list lives in the row.

Residency is a budget: nothing starts at boot unless `resident true`; a delivery (an event row, a
verdict call, an ask) starts the guest, hands it the session and registers it; `idle_ttl` (default
60 s, `0` = never) reaps a quiet session, and the next delivery cold-starts it again. A guest that
declares a Hot event is never reaped — a 200 ms verdict cannot pay for spawn + handshake. An HTTP
declaration has no process to start or reap: a daemon-side poller sends each matching event row
(`POST {"event","event_id","at","args"}`, `application/json`) through a bounded queue (64); a full
queue drops the event, and five consecutive failures disable the endpoint with one log line.

## 3. The wire

Frames are induction-protocol's (`call` / `result` / `host` / `host_reply`, plus the `iterate` arms),
JSON lines, one object per line, stdin/stdout.

```
skiffd → {"type": "initialize", "protocol": 1, …}
guest  → {"type": "hello", "name": "bwfill", "schema": {"on": ["skiff:fill_password"]}}
```

Observe: events land in the append-only log (ns 8) and are pushed to every session that declared the
kind; dispatch returns Pending and the handler may answer later or not at all. A crashed or restarted
extension replays from **its own cursor** — `/events {cursor, limit}` (or `{tail: N}` to anchor at the
newest N rows; `head` is the counter). Delivery is at-least-once; the consumer owns the checkpoint.

Hot intercept:

```
skiffd → {"id": 7, "kind": "call", "event": "skiff:before_navigate", "args": {"url": "https://…", "ctx": "inbox"}}
guest  → {"id": 7, "result": {"verdict": "allow" | "deny" | "redirect", "url": "…"}}
```

Every failure mode fails **open**: no declaring session, expired budget, dropped channel, stalled
queue, unparsable answer. The first non-`allow` verdict in name order wins; `deny` answers the caller
`{"blocked": true, "by": "<extension>", "url": …}` and the verb does not execute; `redirect` rewrites
the url.

Ask — an event that answers:

```
POST /fill_password {url, ctx?, user_hint?} → write a skiff:fill_password row, wait ASK_BUDGET (15 s)
guest → {"id": <row id>, "result": …}
```

The row id is the call id. Failure is **fail-closed** here: no declaring guest, no answer within
budget, or an ambiguous answer is an error string — a late password is worth nothing and a wrong one
is worth less.

## 4. Returning effects

An extension is the decision plane; effects execute in skiffd. The only way back is a `host` frame:

```
guest → {"type": "host", "arm": "invoke", "args": {"verb": "/open", "body": {"url": "…"}}}
```

`invoke` maps onto the same verb table the CLI and console use; a guest never speaks the transport,
never opens a second browser, never binds a port. The arm vocabulary is induction's; skiff implements
`invoke` and `emit` — `iterate` is declined with an explicit error value, `store` has no home here
(extension state lives with the extension). `emit` has no reply by contract: `ctx.emit(event, data)`
appends one event row to the log (kind = event name, args = the data JSON snapshot, at = now) and
pushes the delta, so every subscriber sees it like any other event; an empty or `__`-prefixed name
and a payload over 1 MiB are refused in the host log. A byte payload's JSON spelling
(`{"$acc": "<base64>"}` — acc's byte cell mapping) rides through as the snapshot; the row stores a JSON snapshot string.

Contract notes to carry over from mudra's guest reference (the `bw_fill.py` example):

- match credentials by **URI host**, never by entry name; `rbw get github` answers "multiple entries
  found" for a vault with five accounts;
- narrow by the username the page already carries; refuse if ambiguity survives;
- a locked vault is reported (stdin is the wire, nobody can prompt).

## 5. Modifiers are the light rule path (ns 9)

JavaScript with **no process**, stored in ns 9 and injected per page. For anything that needs state,
compute or network, write a guest instead; for shaping pages, this is the tool. Verbs:
`/modifier_set`, `/modifier_list`, `/modifier_delete`; the console's `modifier` surface edits the
same rows.

A modifier row is `{name, matches, code, enabled, updated_at}` where `matches` holds the shared rule
condition as JSON `{domain, selector, text}` (documented in `docs/SCHEMA.md`): domain `*`/empty =
all, suffix or `/regex/`; optional selector (existence) and optional text (literal or `/regex/`
against page text, or the selected node's text when a selector is given). No content fields means
no DOM lookup. `name` is the human handle and the upsert identity; `code` is the JS source and
cannot be blanked (delete the row instead). Each modifier is its own injected source wrapped in
`try/catch` and logged as `[skiff:modifier] <name>` so one syntax error takes that modifier down
alone.

Writing a modifier does not invalidate a view; the effect path re-injects into live pages where the
carrier allows it, so a modifier takes effect without a reload. Injection itself is part of the P4b
carrier work: the table, verbs and console view are in place, the renderer-side injector is not.

## 6. Ad rules (ns 10)

Two halves that answer one question — *what does this machine block beyond the curated set?*

- **managed** (ns 10): `/adblock_set`, `/adblock_list`, `/adblock_delete` (console `adblock` view).
  The filter string is the upsert identity; a bare host is refused with the `||host^` spelling rather
  than stored as a rule that matches nothing.
- **hand-written**: `~/.config/skiff/adblock.txt` — one DNR `urlFilter` per line, `#` for comments
  (`config::adblock_filters`) — for the list NixOS or a script owns; absent file = no user rules.

Enforcement: the browser process loads the enabled rules and the `file` list into memory at start
(`/adblock_list`) and answers `OnBeforeResourceLoad` with `RV_CANCEL` when a filter matches;
`/adblock_set` and `/adblock_delete` push `/adblock_changed` with the deduplicated effective list, so
a new rule reaches the next request without a reload. The matcher is the DNR `urlFilter` subset
(`||`, `|`, `*`, `^`, `$type` resource-type options; `/regex/` and unknown options are skipped
fail-open) and only applies to `http`/`https`/`ws`/`wss`.

## 7. What is implemented in skiff today

| piece | state |
|---|---|
| Extension hooks ns 18: console `hook` surface + `/hook_set|list|delete`; host reload tick | implemented (2026-12-24): declaration rows (cmd or url+on, idle_ttl, resident, enabled, rule condition), host reads store at start and every 500 ms, ends/restarts sessions when a declaration changes |
| Event / Modifier / Extension hook / AdRule / ExtractRule / Setting tables and their verbs | implemented |
| `skiff:before_navigate` verdict gate | implemented (2026-12-17): host 200 ms fail-open verdict, `/before_navigate` on both carriers before the dispatcher lock, CEF `OnBeforeBrowse` (main-frame http(s) only, non-redirect; deny cancels, redirect rewrites the request url) |
| induction child host (spawn / handshake / fan-out / cursor replay / idle reap) | implemented (2026-12-17, Unix only): resident and on-demand sessions, head-starting cursor (no history replay), event delivery polled every 100 ms, idle reap, `host:invoke` routed to the same dispatcher; `host:invoke` table below |
| `skiff:fill_password` ask face and `rbw` guest | implemented (2026-12-17): `/fill_password` on socket and HTTP before the dispatcher lock (15 s budget, fail-closed), `HostHandle::ask` cold-starts non-resident declarations and routes guest `result` frames by event row id, `b` in the page asks and fills the login form, `scripts/guests/bw_fill.py` answers from `rbw` |
| HTTP notification carrier (`url` + `on` in `extensions { }`) | implemented (2026-12-17): loopback `http://127.0.0.1:port/…` or `localhost` only, one poller per declaration starting at the log head (no history replay), `POST {"event","event_id","at","args"}` with a 64-event bounded queue, five consecutive failures disable it; store event kinds are `skiff:page_open` / `skiff:page_close` / `skiff:tag_set` / `skiff:thumbnail_ready` / `skiff:md_ready`, plus any kind a guest appends with `ctx.emit` |
| `host:invoke` | implemented (2026-12-17): flat `verb` arm routed to `Verbs::dispatch`; booth shape refused with an explicit error |
| `host:emit` | implemented (2026-12-25): `ctx.emit(event, data)` appends one event row (kind = event name, args = data JSON) through `Verbs::host_emit_event` and pushes the delta; no reply by contract; empty/`__` names and payloads over 1 MiB refused with a host log line |
| capture completion events | implemented (2026-12-25): `skiff:thumbnail_ready` (thumbnail worker, after `thumbnail.webp` + `index.yaml` land: `{kind, page_id, ctx, url, title, path, background, colors}`) and `skiff:md_ready` (markdown worker, after `index.md` is written: `{kind, page_id, ctx, url, title, path, bytes, assets}`); `/page_event {kind, page_id, extra}` is the worker callback door, snapshot construction stays under the dispatcher lock |
| loopback HTTP/JSON carrier + WS event stream (`server { port }`) | implemented (2026-12-17): `POST /<verb>` on the same dispatcher, `GET /config`, `/status`, WS `/events` tail-follow |
| `/exec_js` (`POST /exec_js {code, page_id?}` / socket) | implemented (2026-12-17): routed before the dispatcher lock on both carriers; daemon → browser control socket → page wrapper via `__skiff_invoke`; returns `{ok, result}` or `{ok:false, err}`; 10 s timeout; default target is the active page |
| page-text export to a runner | implemented (2026-12-17) through `/exec_js`: `POST /exec_js {"code":"document.body.innerText"}` (or `document.documentElement.outerHTML`) returns `{"ok":true,"result":"…"}` to a pipe/runner; no separate `/page_text` verb — one general extraction primitive instead of a one-purpose verb |
| ad-rule enforcement (`OnBeforeResourceLoad` → `RV_CANCEL`) | implemented (2026-12-17) |

Trust model: the local machine is the boundary, the same ruling as mudra's 8899 surface. Cross-node
identity, if it is ever wanted, belongs to a federation layer.
