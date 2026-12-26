# ADR: one process still has three borders — CEF IPC, a socket, and a hook registry

Date: 2026-12-14  Status: **Accepted** — design only.

## The question

If the store's writer and the renderer host are the same program, do the WS and CDP surfaces disappear? (They are two processes now — the daemon owns the store, one browser process hosts every window and reaches the store only through the daemon — but the question is about the borders, and it stands.) Can an HTTP service be
opened for outside programs alongside it? And with induction already hosting extension children, is a
second mechanism (HTTP/webhook) actually necessary?

## What "one process" removes, and what it does not

CDP goes away entirely: it existed to drive a browser we did not own. Debugging keeps CEF's own
`remote_debugging_port` behind a `--debug-port` flag, off by default — a development tool, not a
product surface.

The console's WS and its HTTP server go away too, and the reason is worth stating precisely: the
console page's JS runs in a **renderer subprocess**, so there is still a boundary — it is just no longer a
network one. It is `CefProcessMessage` through `__skiff_invoke`, which means no port, no listener, no
reconnect logic, no token, no "is the daemon up" state in the UI. A call that used to be
`sendMessage` → service worker → WS → daemon is now a message to the browser process.

So the honest count after the move:

    renderer  ──CEF IPC──▶  browser process (keys, windows, one profile)   no port, no protocol of ours
    browser process ──unix socket──▶ skiffd (store, verbs)                 the store has one writer
    CLI / any local program ──unix socket──▶ skiffd                        one handler table
    foreign programs (agents, scripts, other apps) ──HTTP/WS──▶ skiffd  opt-in, loopback only
    hook children ──stdio (induction)──▶ skiffd                         budgeted, in-band

## Decision 1: the external surface is one handler table with two listeners

The CLI and outside programs want the same verbs. Keeping two implementations would guarantee they drift,
so there is one table and two carriers:

- `$XDG_RUNTIME_DIR/skiffd.sock` — primary. The CLI, and anything that can open a unix socket. No port,
  no bind, permissions are the filesystem's.
- `127.0.0.1:<port>` — HTTP/JSON, plus a WebSocket upgrade for the event stream. For programs that only
  speak HTTP (scripts, agents, `curl`, a browser-less tool). Loopback only; enabled by default with a
  port in `config.kdl` and `off` accepted.

Same verbs, same payloads, one dispatch. HTTP is a convenience for foreign callers, never the console's
road, and never on a critical path inside the daemon.

**Landed 2026-12-15 — the delta frame travels the window lease.** A write moves rows the store marks in
`take_touched`; `skiffd` shapes them (`delta.rs`) into the `/ctx_pages` and `/forest` shapes and pushes
one `/delta` frame down every console window's lease, wherever the write came from — console, CLI, or
the browser process's own `/page_open`. The browser process hands the frame to each console page
(`__skiff_delta`), and the panel patches by id instead of re-reading either list: "initialize once, then
minimal updates" (Fractal's Initialize + Update), not a full re-pull after every write.

**Landed 2026-12-15 — the socket also carries windows, because the store has one writer.** A window
process is a client: `skiffd run` owns the fjall store, and `skiffd window` reaches it only through this
socket (`crates/skiffd/src/client.rs` — one line out, one line back for a verb; one kept connection for
the window's registration, frames down and reports up). Nothing in the window path opens a store, and a
window with no daemon says `no daemon is listening on …` and exits non-zero instead of half-working. That
is what makes two windows at once possible at all: the second process used to die on `FjallError: Locked`
before it ever reached CEF. The launcher starts the daemon if it is absent; `check`, `save` and `collect`
keep their offline paths.

## Decision 2: two hook carriers, one vocabulary — and they are not interchangeable

The distinction that matters is not "internal vs external", it is **does it decide, in band, with a
budget?** That is a property of the call site, not of the program on the other end:

- **stdio carriers (induction children)** sit on decision points: `before_navigate` gets
  `{url, ctx}` and answers allow / deny / redirect inside a 200 ms budget; a miss, a crash or a timeout
  means *allow*. Also used for work that must finish before a page is committed (a DOM rewrite, a fill).
- **http carriers** sit on notifications: `page_open`, `page_close`, `tag_set`, `thumbnail_ready`,
  `md_ready`, and any kind a guest appends through `ctx.emit`. Fire and forget, small bounded queue,
  an endpoint that fails N times is disabled with one line in the log. Their answers are never read.
  (`before_navigate` is the synchronous stdio call, not a log event and never posted to HTTP.)

One registry (extension-hook rows in the store, ns 18; managed by the console's `hook` surface), one event vocabulary (`skiff:before_navigate`, `skiff:page_open`,
`skiff:page_close`, `skiff:tag_set`, `skiff:thumbnail_ready`, `skiff:md_ready`, `skiff:fill_password`, plus guest-emitted kinds via `host:emit`), two carriers. A hook is written once and its carrier is a configuration choice.

Why not collapse them into HTTP alone: an HTTP endpoint on `before_navigate` would put a foreign program
on the navigation critical path — every page load waits on somebody else's uptime, which is exactly the
class of fragility this project exists to delete. Why not collapse them into stdio alone: announcing
`tag_set` to a script would mean spawning a process to tell someone something, and a subscriber that is
down would cost a spawn per event.

## Decision 3: a foreign program that wants a vote writes rules, not questions

The third carrier is the store. A program that wants to influence decisions without being in the
critical path writes data the daemon evaluates in memory: `AdRule` (ns 10) for request blocking, hook
rules for URL classes, tag suggestions as rows. Rules are cheap, auditable, and survive the program's
death — an endpoint that is down changes nothing.

So the shape is: **children decide, HTTP notifies, the store carries standing policy.** A program that
insists on a synchronous veto registers a stdio carrier (a two-line wrapper around whatever it already
does) and accepts the budget — the contract is the budget, not the language it is written in.

## Consequences

- Two carriers to document, one vocabulary to learn; `docs/EXTENSIONS.md` (copied from mudra) grows a
  section per carrier and keeps induction's contract untouched.
- The HTTP listener is a deliberate surface on loopback: it must never grow an unauthenticated bind
  beyond `127.0.0.1`, and its event stream is the only place back-pressure is allowed to drop data.
- `skiff` CLI talks over the socket, not HTTP; the console talks over CEF IPC, not either of them. No
  component uses a transport it does not need.
