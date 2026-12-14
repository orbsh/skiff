# ADR: the daemon is the process; the main window is not the service

Date: 2026-12-14  Status: **Accepted** — design only.

## The question

Should there still be a background service (`skiffd`), or can the main window — the console — be the
service, so there is one fewer moving part? And if there is a daemon, what does putting the renderer
inside it cost?

## Answer

There is one process, and it is `skiffd`. It is not "the main window acting as a service": it is the
process that happens to render windows, one of which is the console. The distinction is not wording —
it is what dies when the console is closed.

CEF decides most of this for us. Every window belongs to one browser process; renderers, the GPU and
the network service are its children. So "a separate UI process" is not an option that keeps things
simple — it is a second process we would have to spawn, keep alive, and talk to, which is precisely the
arrangement that made mudra fragile:

- **window-as-service (rejected).** Closing the console would kill the store, the extension children
  and every swarm window. That is `SingletonLock` in a new costume: a service whose life is bound to a
  window's. A window is a view; a process is a service. The console can still be closed and reopened —
  as a view, by `skiff ui`.
- **daemon + separate CEF host (rejected for v1).** Two binaries, a lifecycle dependency (the daemon
  must spawn and supervise the host, so we re-own spawning and liveness), and every keypress, verb and
  store write becomes a hop across a boundary we own and must version. The benefit is crash isolation
  between the UI and the store; the cost is the whole bug class we are deleting. If the UI thread ever
  proves unkeepable, this is the escape hatch — not the starting point.
- **one process (chosen).** No IPC in the hot path: a key is a callback, a store write is a function
  call, a page row is visible to the console without a round trip.

## Performance and failure surface

- *Latency*: strictly better. Today every verb crosses CDP and a service worker; the extension relay
  alone costs the cold path hundreds of milliseconds (mudra measured 171–214 ms cold, ~150 ms warm, for
  a search that is a local index query). In process it is the query.
- *Memory*: one browser process, one network service, one GPU process, and a renderer per site —
  shared across all windows. Today's arrangement pays a chromium per instance and a full extension
  stack per window, and grows with every window opened.
- *Startup*: CEF initialises lazily. `skiff import`, `skiff tag`, `skiff export` never create a window
  and never initialise the renderer; the store and the socket are up in milliseconds.
- *Blast radius*: a renderer crash kills one page (CEF's model, not ours to design). A UI-thread bug
  takes the store with it. Mitigations, in order of value: keep the UI thread to a thin dispatcher (no
  store scans, no HTTP fetches, no script execution on it — those go to tasks); extensions stay
  subprocesses; fjall writes are small and synchronous; `Restart=on-failure` in the unit covers the
  rest. The store's durability does not depend on a clean shutdown — it is a log-structured engine.

## Consequences

- `skiff` (CLI) is a client: it connects to a unix socket under `$XDG_RUNTIME_DIR` and speaks the same
  verbs the console does. No second store handle, no lock file.
- One lock: the socket's own existence plus an flock on the data dir, so a second `skiffd` refuses to
  start instead of fighting for the store.
- Headless operation is a mode of the same binary (`--no-window`), not a different program.
