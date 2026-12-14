# ADR-0006 — The window is a strip of tabs, the strip is a rail

Status: accepted (2026-12-14). Supersedes the "one window, one page" reading of ADR-0001; ADR-0001's
claim that the page is the chrome still holds, and this is what it means once a window holds several
pages.

## The window

A window holds a **strip** of tabs. A tab is a browser view: its own browser, its own history, its own
scroll position. Switching tabs hides one view and shows another — nothing reloads, because a tab that
reloads is a bookmark.

The **console is a tab like any other**, at the internal address `skiff://panel/`. It is not a special
window, not a side panel, not a modal: it can be closed, reopened, and found again from any page. Two
things follow, and both are the point:

- the console's location is an address (`skiff://panel/`), not a role — anything that can open a page
  can open the console;
- a key that finds the console is a tab lookup, not a mode switch.

The console's `PAGE` view keeps showing **every row**, not only the open ones. It is the archive with a
marker on what happens to be open; hiding closed rows would make it a task switcher, which is not what
it is for.

Pages opened from the console or a hint land in the strip, the console included. **Swarm windows are the
exception**: one page, one window, no strip (ADR-0003's tiling is why it exists). A swarm page still
appears in the console's `PAGE` view like any other page — it is a page the browser holds, just not one
this window's strip keeps.

An eventual tab may hold **several tiles** (a split inside a tab). Not implemented; recorded here so the
strip's model does not assume one view per tab forever.

## The rail

The strip is drawn as a **vertical rail at the left edge**, not as a row of tabs with titles:

- width: the same as the scrollbar's — **one line**, 3 px by default, configurable;
- the scrollbar is a background-less thin bar; the rail sits at the left, the scrollbar at the right,
  and both are that same width;
- **one bar, fixed length** (configurable, default 120 px), vertically centred. Its interior is divided
  into **bands**, one per tab, each in its page's own colour;
- the bar never shrinks and never scrolls. More tabs means **thinner bands**, not a shorter bar: the
  indicator's job is to answer "how many, and which" at a glance, and a bar that changes length answers
  neither;
- every band carries a **one-pixel inset outline whose colour is chosen from the band**: dark edge on a
  pale band, light edge on a dark one. That edge is what makes the indicator visible, because a band is
  filled with the page's own colour and on the page you are looking at that colour *is* its background.
  There is no ring around the bar itself: at three pixels a ring on the outside doubles the width of the
  thing it is meant to frame;
- **hovering a band shows its name**, not a picture: a five-pixel band cannot show a page, and the
  tooltip answers "which tab" precisely.

A tab that holds several **tiled pages** uses the same bar: its band subdivides into sub-bands, one per
tile, each in that tile's theme colour, still without shrinking. Hovering there shows a thumbnail of the
**whole window** together with the title of the tile under the cursor — the window is the unit a reader
recognises, and the tile is what the cursor is over. That thumbnail is not a live grab: a native window
has no pixels to grab (ADR-0007), so it is a collected render of the page, which means hovering a tile
costs one capture the first time and nothing after.

**A tab's own surfaces subdivide its band.** The console used to carry a rotated column of words down
one edge (`page`, `tag`, `hook`, `adblock`, `event`, `extractor`, `setting`); that column is gone. The
page publishes what it can be — name and colour, seven of them — and the rail divides the console's band
into seven sub-bands, the current one bright, the rest dimmed. Hovering names the surface, lowercase,
because those words have always been lowercase. A click sets the surface: the rail is injected into the
console's own page, so the click is a call in that page, not a message.

The consequence worth stating: the indicator is now the *only* place a console surface can be chosen
from, so it has to be legible at six pixels. It is, one band per surface, and the alternative — one
column of words per window — was costing a column of the working area for seven fixed words.

Both the rail segments and the scrollbar may be **rounded or square**, configured independently
(`corner = round | square`, or a radius per surface). This is a taste knob, not a semantic one: the
layout does not change with it.

The numbers are config keys, in the `strip` group: `width` (6), `inset` (4), `length` (120), `corner`
(`round` | `square`). The first two and the last are the **gutter** -- indicator and scrollbar are one
strip seen twice, so they share width, the air between the strip and the window's edges, and end shape;
only `length` is the indicator's own, and the scrollbar's length is whatever it is scrolling.

`inset` exists because a strip glued to the window edge reads as a frame, not as a control: the bar sits
in from the edge by the same amount as the scrollbar does on the other side.

## The scrollbar is the same strip

The scrollbar is drawn too (`scroll.js`), for the same reason and in the same place: the platform's own
bar cannot be three pixels wide, cannot be inserted, and its corners are not ours to shape. So the native
one is removed — `display:none` on the pseudo-element is what actually takes it away in this engine,
because `scrollbar-width` alone left a white track sitting exactly where the line belongs — and a
`position:fixed` line is drawn against the viewport: length proportional to the content, one colour, no
track, **no caps and no border**. At three pixels a rounded end is a rounding nobody can see, and a border
around a line is only a thicker line; `corner` is the indicator's key alone.

It reads its numbers from the same `strip { }` group, so the two halves of the gutter cannot drift apart.
The differences are the two the numbers do not express: the scrollbar's length follows what it scrolls,
and its colour carries no information, where the indicator's length is fixed and its bands carry the
identity of their pages.

### Drawn by the page, not by the window

CEF Views offers no paint hook — `CefViewDelegate` has layout and size, no drawing — so a native rail
is not on the table. The rail is therefore an **injected overlay**: `rail.js` runs in every page's
context, pins a 5px column of segments to the page's own left edge, asks the browser process what tabs
exist (`/rail_state`) and tells it what was clicked (`/rail_activate`). Three consequences worth
naming:

- it cannot be displaced by a layout, because it is `position: fixed` in the page's own compositor;
- every page shows it, so there is no window without a strip, in either mode;
- each segment carries a **hairline ring**. The fill is the page's dominant colour, and on the page you
  are looking at that colour *is* the background — without a ring the indicator is invisible exactly
  where it matters most.

### Where the colours and thumbnails come from

This is the one part that cannot be faked. CEF in native-window (non-OSR) mode gives the browser process
no access to the page's pixels: the public headers in 158.0.7 expose no screenshot and no bitmap, so
neither a dominant colour nor a thumbnail can be computed from what we hold.

Two honest paths, and they are not equivalent:

1. **Page-side heuristics** (chosen for the first implementation): a script in every page reports
   `meta[name=theme-color]`, else the computed background of the body and of the largest visible block,
   else the average of the first large image through a canvas (same-origin only). Cheap, no rendering
   change, and wrong often enough that the colour must be treated as a hint.
2. **Windowless rendering** (the exact path): render each tab off-screen, own the bitmap, and compute
   both the dominant colour and the thumbnail from real pixels. Exact by construction, and it means
   drawing the window ourselves — the whole reason this project exists, but a large change.

The first is implemented; the second stays on the table. Nothing in the rail's layout depends on which
one supplies the colour.

## Keys

Single keys belong to the page (`s`, `d`, `e`, and the hint labels). Everything about the strip or the
console therefore rides on `Alt`:

| key | meaning |
| --- | --- |
| `Alt+c` | the console's tab — focus it, or open it in this window |
| `Alt+k` / `Alt+j` | next / previous tab, wrapping |
| `z` | close this tab; the last tab closes the window |

The same modifier settles the four destinations a hint (or an omnibar entry) can have, without a mode
switch:

| | this tab | new tab, this window | swarm window |
| --- | --- | --- | --- |
| hint | `s` | `S` | `Alt+s` |
| omnibar | `o` | `O` | `Alt+o` |

Background variants (`Alt+Shift`… ) are not bound yet; the four cells above are the foreground four.

## Consequences

- A window's title is the **visible** tab's title. A background tab announcing one must not rename the
  window its neighbour is showing.
- Closing a tab is `try_close_browser`, and the strip removes it in `on_before_close` — a page can also
  go away without anyone pressing `z` (a download, a crashed renderer), and the strip has to agree with
  what exists either way.
- The process ends with the last **window**, not the last browser: a window with two tabs closing both
  must not quit twice.
- CEF allows one *Chrome style* browser view per window. A strip is many views by definition, so both the
  window and the views declare `alloy` runtime style — the only style in which a window may hold several
  browsers.
