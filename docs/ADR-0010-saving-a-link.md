# ADR-0010 — Saving a link is one row, then a picture

Status: **accepted** — implemented 2026-12-14.

## The flow

`skiffd save <url> [--title …] [--no-thumb] [--ctx …]`, and the same thing as a verb
(`/collect {url, title?, no_thumb?, ctx?}`) so an agent can file a link without a shell.

1. **The row is written first** — `collect_page` in the context's instance: a page with `closed_at` set, no
   target, at the end of the list. That is mudra's shape and it is the right one: a saved link is a page
   that was opened and shut, not a new kind of object. The link exists the moment you save it, before
   anything is rendered.
2. `--title` fills the title at once, for a caller that already knows it (an agent writing a brief).
3. Unless `--no-thumb`, the picture is taken off-screen: when a browser process is running, it captures
   inside that process (`/osr_capture`) so the hidden browser shares the windows' profile/session;
   otherwise a child `skiffd collect <url> --out <data>/thumbs/<page id>.webp` runs on the same profile
   root. Its JSON answer supplies the title when the row has none, and the dominant colour.
4. A capture that fails is not a failure to save. The row stands; the missing picture is a missing picture,
   and the reason goes to stderr.

## Why the capture is off-process (or inside the browser process)

An off-screen capture needs CEF initialised, and the daemon does not initialise CEF — it owns the store.
The two cannot swap places inside one process (CEF is initialised once, and a window may not be built
after that choice). So the picture is taken either by the running browser process over `/osr_capture`
(which shares the windows' profile and session) or, when no browser is up, by a child `skiffd collect`
that initialises CEF for its one capture and exits. The child never opens the store, so there is no lock
to argue about while the parent holds it. The row is written here, the picture is written there.

## What this makes possible

Links can be filed before they are read — from a phone, from a script, from an agent that saw a link in a
mail. The store answers "what did I keep", and the picture makes the answer readable at a glance, which is
the whole reason the thumbnail exists (ADR-0007: a stored page must be recognisable without being opened).

## Verified

- `skiffd save http://127.0.0.1:8792/b.html` → `{"ok":true,"page_id":1,"title":"Batch two",
  "thumb":"…/thumbs/1.webp","colour":"#040404"}`, the file is 6 KB, and `skiffd check` reads
  `#1 Batch two — http://127.0.0.1:8792/b.html`.
- `/collect` with a title (`"A brief I named"`) keeps the caller's title; with `no_thumb` it files the row
  and spends nothing.
- A url without a scheme gains one (`127.0.0.1:8792/c.html` → `http://…`), and a failed load no longer
  crashes the collector — closing a browser from inside its own load handler is re-entrancy CEF answers
  with a trap, so the teardown is deferred to a task.
