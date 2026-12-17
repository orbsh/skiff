# skiff extensions — carriers, rules and hooks

An extension is a **subprocess on a pipe**: declared in `config.kdl`, started on demand, never a
network service. It sees what skiff chooses to tell it (page lifecycle events, navigation verdicts)
and answers in the same frames. Copied from mudra's `docs/EXTENSIONS.md`; the browser-specific halves
(Chrome extensions, CDP injection) are removed — skiff owns the renderer (ADR-0001), and the carriers
are ADR-0004's. Where this file and an ADR disagree, the ADR wins.

**Status (2026-12-17):** the store tables, config parser, verb surface, induction child host
(Stdio/Unix, 200 ms verdict gate, ask face), the loopback HTTP listener and the HTTP notification
carrier are implemented. Page text is exported through `/exec_js` (`document.body.innerText` /
`document.documentElement.outerHTML`), which returns JSON to any external script or runner. This
document is the contract those items implement.

> **Scope.** The extension plane and its authoring contract. Window-manager integration is the `wm`
> seam (`crates/skiffd/src/wm.rs`); the collection layouts are `docs/SCHEMA.md` (ns 8 events, ns 9
> hooks, ns 10 ad rules). The design record is [`ADR-0004-surfaces.md`](ADR-0004-surfaces.md); the
> induction wire vocabulary lives in the induction library.

## 1. Three carriers, one vocabulary

A carrier is separated by **does it decide, in band, with a budget?** — a property of the call site,
not of the program on the other end:

- **stdio carriers (induction children)** sit on decision points: `skiff:before_navigate` gets
  `{url, ctx}` and answers allow / deny / redirect inside a **200 ms** budget; a miss, a crash or a
  timeout means *allow*. Also used for work that must finish before a page commits (a DOM rewrite, a
  fill). These are the only carriers that answer.
- **HTTP carriers** sit on notifications: `skiff:page_open`, `skiff:page_close`, `skiff:tag_set`, and
  `skiff:before_navigate` *after* the decision. Fire and forget, small bounded queue; an endpoint
  that fails N times is disabled with one line in the log. Their answers are never read.
- **The store** carries standing policy: `AdRule` (ns 10) and `Hook` (ns 9) are rows a foreign program
  writes without ever being on the critical path. A program that wants to influence decisions without
  waiting on itself writes rules, not questions — an endpoint that is down changes nothing.

One registry (`config.kdl`), one event vocabulary, two carriers for notifications:

```
skiff:before_navigate   {url, ctx}   →  allow | deny | redirect{url}   (stdio, 200 ms)
skiff:page_open         {page_id, url, title, at}       notification
skiff:page_close        {page_id, url, title, at}       notification
skiff:tag_set           {page_id, tag_ids: [full set]}  notification (post-change snapshot, not a delta)
skiff:fill_password     {url, ctx?, user_hint?}         ask; the row id is the call id
```

Why not collapse them into HTTP alone: an HTTP endpoint on `before_navigate` would put a foreign
program on the navigation critical path. Why not stdio alone: announcing `tag_set` would mean
spawning a process to tell someone something. Full reasoning in ADR-0004 Decision 2.

## 2. Declaring a guest

```kdl
extensions {
    bwfill "~/world/skiff/scripts/guests/bw_fill.py"   // absolute or ~/…; relative resolves against this file's directory
    k10r {
        cmd "~/world/k10r/ext/k10r-guest"     // absolute, ~/…, or relative to the config's directory
        idle_ttl 300                          // seconds; 0 = never reap
        resident true                         // start at boot, never reap
    }
}
```

The same `extensions { }` registry also declares HTTP notification endpoints — the carrier is a
configuration choice, not a second registry:

```kdl
extensions {
    notes {
        url "http://127.0.0.1:7788/hook"      // loopback http:// only; answers are never read
        on "skiff:page_open" "skiff:tag_set"  // the event kinds this endpoint receives
    }
}
```

The declaration says only **which process to run** (stdio) or **where to post** and **which kinds**
(http). What a guest listens to is the script's own business: subscriptions are declared in the
script's `interface_schema` in its hello, and the host fans out **only declared kinds** — no
broadcast, no hidden dispatch. Names are free literal strings; this is a static declaration, not a
capability negotiation. An HTTP endpoint has no hello, so its `on` list lives in config.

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
`invoke` only — `iterate` is declined with an explicit error value, `store` has no home here
(extension state lives with the extension), `emit` has no reply by contract.

Contract notes to carry over from mudra's guest reference (the `bw_fill.py` example):

- match credentials by **URI host**, never by entry name; `rbw get github` answers "multiple entries
  found" for a vault with five accounts;
- narrow by the username the page already carries; refuse if ambiguity survives;
- a locked vault is reported (stdin is the wire, nobody can prompt).

## 5. Hooks are the light rule path (ns 9)

JavaScript with **no process**, stored in ns 9 and injected per page. For anything that needs state,
compute or network, write a guest instead; for shaping pages, this is the tool. Verbs:
`/hook_set`, `/hook_list`, `/hook_delete`; the console's `hook` view edits the same rows.

A hook row is `{name, matches, code, enabled, updated_at}`. `name` is the human handle and the upsert
identity; `matches` is comma-separated URL substrings (empty = every page) that a metadata block in
`code` (`@match` / `@include` / `@exclude`) overrides; `code` is the JS source and cannot be blanked
(delete the hook instead). A hook body is a Greasemonkey-style user script — `@run-at` is honoured
(`document-start` default, `document-end`, `document-idle`), `@require` is resolved at store time,
and `GM_setValue`/`GM_getValue`/`GM_deleteValue`/`GM_addStyle`/`GM_log`/`GM_info` exist in the hook's
own function scope (`window` is the page, no sandbox, no `GM_xmlhttpRequest`). Each hook is its own
injected source wrapped in `try/catch` and logged as `[skiff:hook] <name>` so one syntax error takes
that hook down alone.

Writing a hook does not invalidate a view; the effect path re-injects into live pages where the
carrier allows it, so a hook takes effect without a reload. Injection itself is part of the P4b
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
| `config.kdl` `extensions { }` parsing (name, cmd, idle_ttl, resident) | parsed into `/config` |
| Event / Hook / AdRule / ExtractRule / Setting tables and their verbs | implemented (copied from mudra) |
| `skiff:before_navigate` verdict gate | implemented (2026-12-17): host 200 ms fail-open verdict, `/before_navigate` on both carriers before the dispatcher lock, CEF `OnBeforeBrowse` (main-frame http(s) only, non-redirect; deny cancels, redirect rewrites the request url) |
| induction child host (spawn / handshake / fan-out / cursor replay / idle reap) | implemented (2026-12-17, Unix only): resident and on-demand sessions, head-starting cursor (no history replay), event delivery polled every 100 ms, idle reap, `host:invoke` routed to the same dispatcher; `host:invoke` table below |
| `skiff:fill_password` ask face and `rbw` guest | implemented (2026-12-17): `/fill_password` on socket and HTTP before the dispatcher lock (15 s budget, fail-closed), `HostHandle::ask` cold-starts non-resident declarations and routes guest `result` frames by event row id, `b` in the page asks and fills the login form, `scripts/guests/bw_fill.py` answers from `rbw` |
| HTTP notification carrier (`url` + `on` in `extensions { }`) | implemented (2026-12-17): loopback `http://127.0.0.1:port/…` or `localhost` only, one poller per declaration starting at the log head (no history replay), `POST {"event","event_id","at","args"}` with a 64-event bounded queue, five consecutive failures disable it; store event kinds are `skiff:page_open` / `skiff:page_close` / `skiff:tag_set` |
| `host:invoke` | implemented (2026-12-17): flat `verb` arm routed to `Verbs::dispatch`; booth shape refused with an explicit error |
| loopback HTTP/JSON carrier + WS event stream (`server { port }`) | implemented (2026-12-17): `POST /<verb>` on the same dispatcher, `GET /config`, `/status`, WS `/events` tail-follow |
| `/exec_js` (`POST /exec_js {code, page_id?}` / socket) | implemented (2026-12-17): routed before the dispatcher lock on both carriers; daemon → browser control socket → page wrapper via `__skiff_invoke`; returns `{ok, result}` or `{ok:false, err}`; 10 s timeout; default target is the active page |
| page-text export to a runner | implemented (2026-12-17) through `/exec_js`: `POST /exec_js {"code":"document.body.innerText"}` (or `document.documentElement.outerHTML`) returns `{"ok":true,"result":"…"}` to a pipe/runner; no separate `/page_text` verb — one general extraction primitive instead of a one-purpose verb |
| ad-rule enforcement (`OnBeforeResourceLoad` → `RV_CANCEL`) | implemented (2026-12-17) |

Trust model: the local machine is the boundary, the same ruling as mudra's 8899 surface. Cross-node
identity, if it is ever wanted, belongs to a federation layer.
