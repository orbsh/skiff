# Migration: copy mudra, then replace its transport

The first release is mudra with a different renderer underneath. Code that has nothing to do with the
browser is copied, not rewritten; data is copied, not converted.

## Copied verbatim (package renamed, code untouched)

    mudra/crates/mudra-store    → skiff-store     store schema, verbs, tests
    mudra/crates/tag-forest     → tag-forest      tree, capsules, rank axes
    mudra/crates/mudra-panel    → skiff-panel     the console (now Solid + TypeScript in ui/)
    mudrad/src/control.rs       → skiffd/control  the verb surface
    mudrad/src/config.rs        → skiffd/config   KDL config, keys, aliases
    mudrad/src/os.rs            → skiffd/os       process/lock/path/signal seams
    mudrad/src/wm.rs            → skiffd/wm       window-manager capability (niri)
    mudrad/src/{store,recall}   → skiffd/*        recall index and ranking

The console's transport is the one piece that must change inside the panel: the extension bridge
(`chrome.runtime.sendMessage`) becomes `window.__skiff_invoke`. Everything above that line — views,
rows, filters, the tag tree, the rank controls — stays as it is.

## Deleted, not ported

    src/spawn.rs                  external browser process, SingletonLock, PDEATHSIG
    src/cdp/*                     tungstenite client, JSON-RPC router, /json poll
    frontend/                     the MV3 extension (manifest, sw.js, content.js, shared/*)
    extensions/adblock/           DNR ruleset — becomes AdRule rows in the store (ns 10)
    cli: targets / reopen / kill  process verbs

## Data

    ~/.local/share/mudra/store        → ~/.local/share/skiff/store
    ~/.local/share/mudra/md           → ~/.local/share/skiff/md
    ~/.local/share/mudra/extensions   → ~/.local/share/skiff/extensions
    ~/.local/share/mudra/profiles     → not copied (they are chromium profiles)
    ~/.config/mudra/config.kdl        → ~/.config/skiff/config.kdl
    ~/.config/mudra/local.kdl         → ~/.config/skiff/local.kdl
    ~/.config/mudra/adblock.txt       → read once, imported as AdRule rows

The store is copied as a directory, with the same okm revision pinned in `Cargo.lock` as mudra used at
copy time: a store is only readable by the generation that wrote it, so the first skiff release pins
okm and lets a later bump do the conversion explicitly (`/export` → `/import`), exactly as mudra did
when its own layout moved.

`profiles/` is the one thing that cannot come along: cookies, logins and the extension's storage live
in chromium's profile format and CEF's is a different directory. Logins are re-entered once, or filled
from `rbw` — which is the direction ADR-0001 already takes.

## Order of work (each step compiles and is testable alone)

1. `skiff-store` + `tag-forest` + `skiff-panel` in a workspace; `cargo test --workspace` green.
2. `skiffd` with the store and the copied verb surface, transport = unix socket; `skiff` CLI talking to
   it; the console served over the socket (plain HTTP is fine for this step).
3. CEF window + keys + error page (PLAN P2), still without verbs.
4. The verb surface bound to the window: `OnTitleChange`/`OnAddressChange` write page rows; `x` closes;
   `open` creates.
5. `skiff://panel/` replaces the HTTP console; the console's transport becomes `__skiff_invoke`.
6. Modes and hints (PLAN P3), extensions and request filtering (PLAN P4).

## What "migrated" means

A page opened in skiff appears in the console with its title, url, ctx and rank; a tag attached in the
console is on the row when the page is reopened; `export` from skiff and `import` into mudra round-trip
the same store. The old store directory is kept untouched until that check passes twice.
