# ADR-0009 — Tiling inside a tab is wired, and does not lay out yet

Status: **Withdrawn by ADR-0011** (2026-12-18). The pane model was removed: a tab is one browser view
again, and side-by-side pages are separate window instances (main + sidecar N) that the WM tiles.

## What is built

A tab is no longer one view: it holds **panes**, each with its own browser, and the tab's band in the
indicator subdivides into one sub-band per pane — the same rule the console's surfaces follow (ADR-0006).
`/tile_open {url}` opens a page as a new pane of the active tab; `/tile_info` reports every pane's view
bounds, its visibility and the window's size, which is the probe a tiling bug has to be diagnosed against.
The rail subdivides a tiled tab's band, each sub-band in its pane's colour and named by its title, and a
click focuses that pane (`/rail_activate {index, pane}`).

None of it is reachable by a key. `t` (tile a link beside this page) is deliberately unbound: a key that
opens a page nobody can see is worse than a key that does nothing.

## The finding

**CEF's window re-fills a child view on its own layout pass, and no `set_bounds` survives it.**

Measured, in this order, all with a two-pane tab in an 873 px wide window:

| attempt | result |
| --- | --- |
| `add_child_view` + `set_bounds` on show | 436 / 873 — the first pane kept its half, the second was refilled |
| … + the same bounds re-applied on a UI task one turn later | 873 / 873 — both refilled; the pass runs after the task |
| `set_to_box_layout` (horizontal, `default_flex` 1) | 233 / 640 — a share, but not an equal one |
| … + `set_flex_for_view(child, 1)` for every child, including late ones | 233 / 640 — unchanged |
| `add_overlay_view(view, DockingMode::CUSTOM, 1)` + `set_bounds` | bounds are 436 / 437 **and** both visible, but the page inside reports `innerWidth` 0 — an overlay does not size the browser it holds |
| overlay + `CefBrowserHost::was_resized()` after `set_bounds` | still 0 |

Two facts fall out, and they are the useful residue of the attempt:

- **A child view belongs to the window's layout.** It is re-sized by CEF on every pass, so `set_bounds`
  is not a way to place one. `CefWindow`'s fill layout has no "browser view" exception.
- **An overlay view belongs to nobody** — it holds the bounds we give it, and that is why it is the only
  placement that survives; but a `CefBrowserView` placed in the overlay renders an empty surface. Its
  browser is never told to size itself, and `was_resized` does not fix it because the view's native
  widget is not in the layout.

The 233 / 640 numbers suggest the box layout is honouring a minimum width on the browser view (640 for a
Chromium surface is plausible) and giving the leftover to the other child, but that is inference, not
measurement.

## What would open this again

1. **A horizontal box layout with per-child flex, and a look at why it is 233 / 640.** If a browser view
   carries a 640 px minimum, tiling narrower than that is impossible and the design has to say so.
2. **A custom `CefLayout`.** Closed, not a binding gap: CEF's C API defines `cef_layout_t` with only `as_box_layout`, `as_fill_layout` and `is_valid` — no callback an embedder can implement — so embedders get BoxLayout and FillLayout and nothing else. Only a future CEF change (or C++ hosting) could open this.
3. **Swarm windows and the compositor.** ADR-0003 already has one window per page and lets niri tile.
   Tiling *inside* a tab may be the wrong shape against CEF's grain, and the honest alternative is a
   swarm of windows that the WM arranges — at the cost of losing "one tab, several pages".

Until one of these lands, a tab is one page again in every path a key can reach, and the pane structure
stays because it is the model the rest of the design describes.
