# ADR: swarm and nest windows, with four hint destinations

Date: 2026-12-14  Status: **Superseded by ADR-0011** (2026-12-18) — swarm was a technical limitation
of driving chromium `--app` windows, not a feature; window instances (main + sidecar N) replace both
modes.

## Context

mudra has exactly one window mode: a page is a window, tiled by niri, placed on a workspace, its width
remembered. That is right for reading a flood — a column per page, one keystroke to the next — and wrong
for the long tail: checking three things, comparing two pages, keeping one open while scrolling another.
A normal browser is better at the long tail, and mudra cannot become one, because its windows are
chromium `--app` windows it can only place, not design.

With CEF the window is ours, so both shapes can exist in one program — and the choice belongs to the
moment a link is followed, not to a global setting.

## Decision

Two window modes, both always present at runtime — a window's shape is its tab list:

- **swarm** — one window per page. The WM is asked for workspaces, focus and column width through the
  `wm.rs` capability interface (niri today). This is a *capability*, not a dependency: with no WM the
  windows still open, they just do not tile.
- **nest** — one main window with pages as tabs: one CEF browser per tab, stacked inside the
  window, with the rail drawn per page and switched by the key table. The console is a tab like any
  other: it is opened because the index is a page, not because a window owns one.

The console is the main window in both modes. Swarm windows are siblings of it, not children of a tab.

Hints choose the destination, each with a foreground and a background form:

    hint          open in place                       (mudra: hint)
    hintTab       open as a tab in the main window     (foreground: switch to it)
    hintTabBg     ... without switching
    hintSwarm     open as its own window, focused      (mudra: hintNew)
    hintSwarmBg   ... without taking focus

Background means what it says in both cases: the page is created, recorded and loaded, and nothing is
raised. A background tab is marked unread; a background swarm window is created unfocused and left for
the WM to place. Implemented 2026-12-17 as `hintTabBg` (`Alt+Shift+s`) and `hintSwarmBg`
(`Alt+Shift+o` / `Alt+Shift+w`).

## Consequences

- **A window does not record a mode.** Its shape is its tab list, and the only two facts a mode would
  have to express are already in that list: a window holding the console page is the main (nest)
  window, and every other window is a page of its own. Storing a flag would make a second source of
  truth that can disagree with what is on screen — a "swarm" window holding two tabs, a "nest"
  window with no console — and the mode of a *link following* is the key you pressed, not the window
  you were looking at (`s` here, `S` a tab, `Alt+s` a window). Promotion and collapse are then just
  moving a browser between windows, with nothing to flip.

- One browser per tab, N per window: memory is bounded by a policy, not by hope. Tabs that have been
  idle for a configurable time are dropped (navigation discarded, row kept) and reload on activation.
- A tab can be promoted to a swarm window and a swarm window can be collapsed into a tab; both are
  window operations, so the page's identity in the store does not change.
- The hint UI is ours in both modes (an injected leptos layer), so a hint's label, size and key are the
  same whether the target is a tab or a window.
- The WM path stays the only place that knows about workspaces. Nest mode works without any WM
  cooperation at all, which is what makes the WM dependency a fallback rather than a requirement.
- Keymap grows by four entries (`hintTab`, `hintTabBg`, `hintSwarm`, `hintSwarmBg`); mudra's `hint` and
  `hintNew` keep their meanings and their keys.
