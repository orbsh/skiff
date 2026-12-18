# ADR: the daemon is the process; the main window is not the service

Date: 2026-12-14  Status: **Accepted**

## The question

Should there still be a background service (`skiffd`), or can the main window — the console — be the service, so there is one fewer moving part? And if there is a daemon, what does putting the renderer inside it cost?

## Answer

One binary, two processes, each the only owner of one thing:

- `skiffd run` opens the store, binds `$XDG_RUNTIME_DIR/skiffd.sock` and answers verbs on it. It never boots a renderer; `check`, `save` and `md` are the same binary's other paths, and none of them makes a window.
- `skiffd browse` is the browser process. It boots CEF, owns the profile, and every window of the session is a window of it. It opens no store: pages are rows in a store it reaches over the daemon's socket, exactly as the CLI does.

Neither of them is the console. The console is a tab (`skiff://panel/`) inside the browser process, and closing it kills nothing — not the store, not the other windows, not the keys. That is the distinction this ADR exists to keep: a window is a view, a process owns something.

Chromium settles how many processes that can be. There is exactly one browser process per profile, and a second one sharing `root_cache_path` is told `Opening in existing browser session.`, returns 0 from `cef_initialize`, and exits with no window and no error a reader could act on. So "a process per window" is not a shape CEF offers; what it offers is many windows in one process, which is also the only shape in which two windows share a cookie jar.

## Windows are verbs

Opening a window is a request, not a boot. The browser process listens on `$XDG_RUNTIME_DIR/skiffd-window.sock` — beside the daemon's, because the two are faces of one session — and answers three verbs about itself: `/window_open` (a url, or `restore` for the last session), `/host_status` (pid, window count, socket) and `/host_tabs` (what each window is showing). Everything else a caller wants is the daemon's, on the daemon's socket, which is what keeps this from growing into a second verb table.

`skiffd window <url>` is that request's client: it asks the browser process that is already running and starts one only when nothing answers (`host::ensure_window`, whose `start` closure is the caller's, because starting a process is the one part of this that is not a socket). The answer is written once CEF has made the OS window, so "the command returned" and "the window exists" are the same fact — and a browser process that will not open it says why, in words, instead of leaving a blank screen.

No url is not `about:blank`: it is the browser as the reader left it. When that call is what starts the process, its first window is the last session's pages, restored into one window (`/session` on the daemon); when one is already serving, the new window is the index page, because a window full of pages that are already on screen would be a duplicate.

The reverse direction is the same protocol with the connection kept: a window registers (`/window_register`), that connection becomes its lease, and the daemon writes ordinary verb frames (`/focus_page`, `/window_open`) down it. One verb table, two carriers, no second vocabulary.

## The alternatives, and what became of them

- **window-as-service (rejected).** Closing the console would kill the store, the extension children and every other window. That is `SingletonLock` in a new costume: a service whose life is bound to a window's. The console can be closed and reopened as a tab — `a` in any page, or `skiffd window skiff://panel/`.
- **a process per window (rejected, built, rejected again).** It was the first shape that ran, and it needed a profile directory per window (`cef-cache/w<pid>`, swept on the way in) because of the singleton rule above. Two windows then kept two cookie jars and no window could see another's login, which the reader refused. Everything that made that shape work — the pid in the cache path, the sweep of dead pids, the hope that chromium's second-process behaviour would stay readable — is gone with the shape.
- **the renderer inside the store's own process (the first draft, not what landed).** The reasoning was that a separate UI process is one we must spawn, supervise and talk to. Measurement put the renderer elsewhere anyway, so the cost was paid at the smallest size it comes in: one socket with three verbs, and a `start` closure that spawns `skiffd browse` detached and polls that socket. What it buys is that the store is not in the process that renders a page, so a UI-thread bug loses windows and leaves the data.
- **one process for the windows (chosen).** No IPC in the hot path of a window: a key is a callback, a tab switch is `set_visible`, a page row is visible to the console over the same socket the CLI uses.

## Performance and failure surface

- *Latency*: a verb is one line each way over a unix socket, and the store call behind it is a function call in the daemon. No CDP, no polling, no service worker — mudra measured 171–214 ms cold for a search that is a local index query.
- *Memory*: one browser process, one network service, one GPU process, and a renderer per site, shared across every window.
- *Startup*: the store and the socket are up in milliseconds; CEF initialises only when something asks for a window.
- *Blast radius*: a renderer crash kills one page (CEF's model, not ours to design). A UI-thread bug takes the windows with it, and the store survives in the daemon. The browser process is a client, so a daemon that dies is reported (`lost()`) rather than turned into windows that quietly do nothing, and the launcher starts a daemon when none answers.

## Consequences

- The `skiff` wrapper and `skiffd call` are clients: a unix socket under `$XDG_RUNTIME_DIR` and the same verbs the console and the windows speak. No second store handle, no lock file of their own.
- Two locks, one per thing that must be unique, both flocks taken before a socket is bound: `skiffd.lock` in the data directory for the store's one writer, `browser.lock` beside it for the one browser process. A second instance refuses in a sentence instead of fighting for the store or being killed later by chromium's own singleton.
- The profile is one directory, `<data>/cef-cache/profile`, with no pid in it. `collect` and `md` keep `cef-cache` itself as their root on purpose: a different `root_cache_path` is a different singleton, which is how an off-screen render boots while windows are open.
- Headless operation is a subcommand, not a flag: `check`, `save`, `md` and `collect` never create a window.
