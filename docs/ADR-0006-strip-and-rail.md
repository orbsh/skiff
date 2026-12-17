# ADR-0006 — The window is a strip of tabs, the strip is a rail

Status: accepted (2026-12-14). Supersedes the "one window, one page" reading of ADR-0001; ADR-0001's
claim that the page is the chrome still holds, and this is what it means once a window holds several
pages. Amended 2026-12-15: the rail draws **one chip per tab**, not one bar divided into bands. A plain page is
one chip; a tiled tab and the console are **groups** whose internal pages share one chip. The console
is the one page that pads its content right to clear the rail; ordinary pages do not, because indented
pages would read as a tab bar and a blank strip of a foreign colour could mismatch their background.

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
it is for. One row is the active page — the visible pane of the focused window, in either window mode —
and it wears the console's selection mark (chip colour + amber edge), not a row someone pressed: the
browser process owns every window, so it answers the question directly and pushes `__skiff_set_active`
to every console page (a console loaded later reads `/active_page`). Switching to the console tab does
not clear the mark: the index is read *from* the console while the page it names was the last one on
screen.

Pages opened from the console or a hint land in the strip, the console included. **Swarm windows are the
exception**: one page, one window, no strip (ADR-0003's tiling is why it exists). A swarm page still
appears in the console's `PAGE` view like any other page — it is a page the browser holds, just not one
this window's strip keeps.

An eventual tab may hold **several tiles** (a split inside a tab). Not implemented; recorded here so the
strip's model does not assume one view per tab forever.

## The rail

The strip is drawn as a **vertical rail at the left edge**, not as a row of tabs with titles:

- width: the same as the scrollbar's — **one line**, 4 px (logical) by default, sitting on the window's edge (`inset` 0); both numbers are configurable;
- the scrollbar is a background-less thin bar; the rail sits at the left, the scrollbar at the right, and both are that same width;
- **one chip per tab**, a solid block each, with a gap between them; the group is vertically centred.
  A plain page is one chip (weight 1). A tiled tab is one **group chip** whose panes share its interior
  (weight N = panes); the console is the tab-like group whose surfaces share its interior (weight N =
  surfaces). Separate tabs never merge — the gap between chips says "another tab starts here". One bar
  divided into bands was the first design and it was wrong: with several pages the bands ran together
  into one continuous strip, and the one thing an indicator must show — where one page ends and the next
  begins — was the one thing it could not;
- every chip is a **solid block of colour**, and what separates the active page from the rest is strength
  rather than a frame: the active chip is at full opacity, the others are the same colours at half. That
  is how a carousel draws its dots, and it is the only treatment that survives a four-pixel width — a
  hollow border needs thickness to read, and a ring around the chips doubles the width of the thing it
  frames. How the active page reads is its own `strip { active }` choice, independent of gradient:
  `highlight` (default) is strength — full opacity against the others at half; `expand` is shape —
  every chip stays at half opacity (hover still lights one up) and the active chip takes the left
  inset as thickness, sitting flush on the page edge and staying in line on the right.
- the gap between chips is `width` by default, and it is the strip's only air: the line itself sits on
  the edge, so the gap is what separates one page from the next;
- `length` is the **maximum height of one indicator** (not a total budget). No chip, group included,
  is taller than it. When the window is short, one page's height `unit` shrinks to `min(length, (view -
  2×gap) / total_pages)`; each group chip is `min(length, N × unit)` — N times a normal tab, or the
  maximum, whichever is smaller. Shrinking counts a group by its internal page count and ignores gap
  differences. With length 252 and a 9-surface console plus three pages (view 900), console = 252 (capped), pages =
  88 each; a 2-pane group + one page gives group = 2 × page; with only a 2-page group it caps at 252;
- **hovering a chip shows a card**, not the chip itself: the page's collected thumbnail to the right of the gutter with the full title wrapped below it (a card with the title alone when no thumbnail has been collected yet — hovering reads `/thumb` and never renders; a missing one kicks a background capture and asks again). A four-pixel chip cannot show a page; the card is the off-screen render cached under `<data>/thumbs/<id>.webp` (ADR-0007).

A tab that holds several **tiled pages** is one group chip, divided into one sub-band per tile, each in
that tile's theme colour; clicking a sub-band activates that pane (the rail sends `/rail_activate {index,
pane}`), clicking the surrounding hit rectangle activates the tab. The hit rectangle extends outward to
the page edge: the visual inset gap is air to the eye but not to the pointer, and nothing inside the
page content past the chip is part of the hit area (`.hit` width = `inset + width`). Hovering the group
shows the card for the tab's own page (the console's page id is 0, so a console chip or one of its surface
parts shows the wrapped title alone; a pane part shows that pane's card). The same rule makes the console's
surfaces one group chip with one sub-band per surface.

**A tab's own surfaces colour its chip's interior.** The console used to carry a rotated column of words
down one edge (`page`, `tag`, `hook`, `adblock`, `event`, `extractor`, `setting`, `about`); that column is gone.
The page publishes what it can be — name and colour, nine of them (`keys` joined in 2026-12-16) — and the
console's chip divides internally into nine parts, the current one bright, the rest dimmed. The chip stays
one object: its outside is the console's own boundary, its inside is what the console is made of. Hovering
names the surface, lowercase, because those words have always been lowercase. A click sets the surface: the
rail is injected into the console's own page, so the click is a call in that page, not a message.

The `about` surface is static build metadata: the version always, and when the console was built inside a git checkout, the short commit sha and its subject (with `-dirty` when the work tree was not clean). `crates/skiff-panel/ui/build.sh` runs git and writes `ui/src/about.generated.ts` before invoking `tsc`; a build without `.git` shows only the version.

The consequence worth stating: the indicator is now the *only* place a console surface can be chosen
from, so it has to be legible. It is, one sub-band per surface, and the group height gets N times a
single page's share (capped at the configured maximum) rather than being squeezed into one page's slot.
The alternative — one column of words per window — was costing a column of the working area for nine
fixed words.

### The console clears the rail; ordinary pages do not

The rail is an overlay at the left edge, so the console pads its own content right by the rail's
clearance (`--skiff-rail-clear`, set by `rail.js` from `inset + width` plus a small breathing gap;
`.panel { padding-left: var(--skiff-rail-clear) }`) and lets the blank column be the console's own
background (`body`/`--bg`), i.e. it uses the console page's existing whitespace rather than a new
coloured bar. Ordinary pages are **not** inset: an inset column on every page would read like a tab bar,
and a blank strip painted with anything other than the page's own background would mismatch the page.
The rail remains a fixed overlay for them.

The rail's chips are **square by default and rounded only when `corner` is true** — a boolean, not a
word (`corner true`); the scrollbar has no cap to shape. This is a taste knob, not a semantic one: the
layout does not change with it. Separate chips are also why `corner` finally reads: it shapes each
chip's two ends, where it used to shape only the bar's outermost ones.

The keys live in the `strip` group: `width` (4), `inset` (0), `length` (120), `corner` (false — true rounds) — plus the gap, which is `width` and therefore not a key of its own. The first two and the last are the **gutter** -- indicator and scrollbar are one strip seen twice, so they share width, the air between the strip and the window's edges, and end shape; only `length` is the indicator's own, and the scrollbar's length is whatever it is scrolling.

The three numbers are **logical pixels** — CSS pixels, which is what a reader means by "four". A setting that meant a
different thickness on a different monitor would ask its owner to know their display's scale factor, and a
browser has no business asking that: the same number must look the same on every screen. The one place the
scale factor appears is the compositor's.

`inset` is how far the line stands off the window's edge, and it is 0 by default: the strip is a stack of chips rather than one bar, and a chip that reaches the edge reads as the boundary of the page it names — the same thing a scrollbar is at the right edge — where a chip held a few pixels off reads as an ornament hanging beside nothing. A frame is a border on every side of a rectangle; one line down one side, as tall as its own content, is a gauge. At `width` 4 an `inset` of 4 also spends as much width on air as on the line itself, and takes that width from the page on both sides. It stays a key for a reader who wants the air back.

## The scrollbar is the same strip

The scrollbar is drawn too (`scroll.js`), for the same reason and in the same place: the platform's own
bar cannot be four pixels wide, cannot be inserted, and its corners are not ours to shape. So the native
one is removed — `display:none` on the pseudo-element is what actually takes it away in this engine,
because `scrollbar-width` alone left a white track sitting exactly where the line belongs — and a
`position:fixed` line is drawn against the viewport: length proportional to the content, one solid colour,
no track, **no caps and no border**. At four pixels a rounded end is a rounding nobody can see, and a border
around a line is only a thicker line; `corner` is the indicator's key alone.

It reads its numbers from the same `strip { }` group, so the two halves of the gutter cannot drift apart.
The differences are the two the numbers do not express: the scrollbar's length follows what it scrolls,
and its colour carries no information, where the indicator's length is a budget shared out and its chips
carry the identity of their pages.

Whole-page and half-page moves also draw **the page-break marker**: one line of colour at the old
screen's boundary, a gradient falling toward the side the new content came from, gone after about a
second. It is the same page-side script (`markBoundary` in `scroll.js`), ported from mudra with its
reasoning (`docs/mudra/ADR-page-break-marker.md`): placement is measured from `scrollTop` before and
after, the hue is `scroll { markColor }`, and the two alphas and the line height are fixed. A paging
move whose boundary lands off screen draws nothing.

### Drawn by the page, not by the window

CEF Views offers no paint hook — `CefViewDelegate` has layout and size, no drawing — so a native rail
is not on the table. The rail is therefore an **injected overlay**: `rail.js` runs in every page's
context, pins a column of chips to the page's own left edge, asks the browser process what tabs
exist (`/rail_state`) and tells it what was clicked (`/rail_activate`). Three consequences worth
naming:

- it cannot be displaced by a layout, because it is `position: fixed` in the page's own compositor;
- every page shows it, so there is no window without a strip, in either mode;
- its numbers are **logical pixels** — the same number looks the same on every display.
  A four-pixel chip authored in CSS paints seven physical pixels on a 1.75× display, and the reader is
  the one who notices.

Each tab therefore carries its own copy of the rail. A genuinely window-level layer is not available
in this shape: CEF Views has no paint hook, and a `CefBrowserView` placed in an overlay renders an empty
surface (ADR-0009). What is available is to make the copies read as one fixed bar, and that is done in
two places: the browser process pokes **every tab's** frame on each state change (`Strip::notify`, not
only the visible one), so a hidden tab already holds the current geometry, colours and active marks when
it is shown; and `rail.js` keeps one stable DOM node per chip and updates its styles in place, rebuilding
the chip list only when its structure changes (tab added/removed, pane/section count changed). Switching
from the index to a page consequently flips visibility and opacity, not a freshly painted rail.

### Where the colours and thumbnails come from

This is the one part that cannot be faked. CEF in native-window (non-OSR) mode gives the browser process
no access to the page's pixels: the public headers in 158.0.7 expose no screenshot and no bitmap, so
neither a dominant colour nor a thumbnail can be computed from what we hold.

Two honest paths, and they are not equivalent:

1. **Page-side heuristics** (chosen for the first implementation): a script in every page reports
   `meta[name=theme-color]` when it is chromatic and distinct from the background, else the most
   prominent chromatic colour among the visible elements' computed styles (backgrounds weighted by
   area, text by length); the background and white/black/grey are excluded. Cheap, no rendering
   change, and still a hint.
2. **Windowless rendering** (the exact path): render each tab off-screen, own the bitmap, and compute
   both the theme colour (most frequent chromatic bucket after discarding the border's background
   cluster) and the thumbnail from real pixels. Exact by construction, and it means drawing the window
   ourselves — the whole reason this project exists, but a large change.

In the current code a live tab's solid colour comes from `colour.js` (meta/contrast fallback), while
windowless capture supplies the derived artifacts under `<data>/thumbs/`: `<id>.webp` for the hover
preview and `<id>.json` for the palette. `/thumb {page_id}` reads the webp if present (missing means
empty; `/shot` is the verb that renders once on demand), and `/page_palette {page_id}` reads the sidecar
for `strip { gradient true }`, which paints each chip as a share-weighted `linear-gradient` and falls
back to the reported colour when no palette exists. Hovering a chip (or a pane part) shows the title and
preview to the right of the gutter; the preview layer is page chrome like the rail, fixed and
pointer-events:none.

### One command line, many commands

The omnibar is a command line, not an address box with extra keys. Its engine is the independent
`commandline.js` module (`window.__skiff_commands`): a registry of commands, a parser for
`<command> <argument>`, and a completion interface (`preview` synchronous, `complete` async,
`placeholder`, `delay`, `run`) that the panel only draws. A command is a plain object
`{ name, desc, placeholder, complete, preview, run }`; any page script can add one with
`__skiff_commands.define(...)`, and the config's top-level `commands { name { url "…{q}…"; desc "…";
placeholder "…"; destination "tab" } }` adds URL-template commands through the same call.

Every way in is the same line with a different prefill: `o`/`q` → `open `, `O`/`Q` → `new `,
`Alt+o` → `new ` (new window), `p` → `pages ` (every open page across all windows), `Alt+a` →
`console `, `:` → blank command line. `:q` closes the
page that asked (the same act as `z`, refused on the console). `open ` and `new `
share the address completer (typed address/search row, live pages, ranked history), with placeholder
and destination derived from the command and invocation; `console ` lists the console's published
surfaces in their fixed order, never ranked. Enter on a command-name row fills `name ` rather than
closing the panel. `Alt+digit` takes the first ten rows directly (`0` is the tenth), in every mode.

## The bottom status bar is page chrome

The bottom strip belongs to a recorded page, not to every page: `statusbar.js` asks `/page_self` (the browser process answers its pane's store row id; the console is 0), and renders nothing when no row exists. The console gets a separate compact bottom-right bar (`width:max-content`, no action cluster) showing the transient message and the `.tree` scroll percentage. It is injected alongside rail/scrollbar and uses the same page-side approach (CEF Views has no paint hook). The action cluster is `statusui.js`: Mark (unread ↔ read), Pin (orthogonal; pin is changed only here), two RankFuse controls (importance/urgency, five fixed candidates) and the tag pill + picker, built from the same Solid runtime (`solid.js`) ported from mudra. The bar's full-width form carries the title, hover/link message, the tag pill, the controls and the scroll percentage; `status { actions false }` falls back to a bottom-right single-line chip, while an untracked non-console page gets no bar at all. Reads go to `/page_get` (row fields plus tag paths); writes use `/set_state`, `/set_pin`, `/set_rank`, `/set_tags`, each of which updates the row by id and comes back through `/delta` → `__skiff_page_delta` (the console keeps `__skiff_delta`; `app::delta` calls both names on every pane). Console rows therefore only toggle read/unread — the three-state `unread → read → pinned` click is retired (ADR-0006's earlier row description in mudra docs does not apply to skiff).

## Keys

The table is mudra's whole set, not a subset of it: a reader who came from mudra should not have to learn a second keymap for something skiff still does. `app::shortcut(key, alt)` is that table — one pure function, `Option<Action>`, no match arms hidden in the key handler — and `tests/keys.rs` asserts every row of it without a display, which is the difference between "I bound it" and "it is bound".

| key | meaning |
| --- | --- |
| `s` / `S` / `Alt+s` / `Alt+Shift+s` / `Alt+Shift+o` | hints: foreground and background destinations below (`Alt+Shift+w` aliases `Alt+Shift+o`) |
| `o` / `O` / `Alt+o` | the omnibar prefilled `open ` (here) / `new ` (new tab) / `new ` (new window), the same three (`q`/`Q` are `o`/`O`'s second names) |
| `p` | the open pages across all windows in the omnibar prefilled `pages `, most recently viewed first (MRU); the row marker is a square for a nest window and four corners for a swarm window |
| `a` | toggle the index tab |
| `:` | the blank omnibar command line (commands `open`, `new`, `console`, `pages`, `q`, and user-defined ones) |
| `Alt+a` | the console's own surfaces in the omnibar prefilled `console `, in fixed order: arrows/`Tab` move, `Enter` picks, `Alt+1..9`/`Alt+0` take the first ten rows directly (`Alt+1..7` still pick a surface directly on the console) |
| `Alt+j` / `Alt+k` | next / previous tab, walking the window's tabs in MRU order (most recently viewed first), wrapping (`j` down/older, `k` up/newer) |
| `x` / `c` | the same MRU walk under mudra's names: previous / next page/tab (the left-hand pair; mudra's `w`/`r` are history back/forward) |
| `z` | close this page, marking it read; on the console it does nothing; a main-window page only closes its tab, while the last page of a window without a console (swarm) takes the window with it |
| `Z` | close this page, mark it unread, and return to the index of the window holding the console (a swarm window closes and raises another window's console) |
| `e` / `E` | half a page up / a page up |
| `d` / `D` / `SPC` | half a page down / a page down |
| `j` / `k` | one line down / up |
| `h` / `l` | one column left / right |
| `g` / `G` | the top / the bottom |
| `w` / `r` | back / forward in the page's own history |
| `f` | reload |
| `i` | the caret in the page's first field |
| `?` | the keymap help overlay (`help.js`, reads `/keymap`) |
| `m` | the page as markdown |
| `y y` / `y t` | copy the address / the title; the second key has 1200 ms |

The plain key is the move a reader repeats and its shift form the one taken when skipping ahead, which is why `d` is half a page and `D` a whole one, and why `SPC` is page-down's second spelling — where a thumb already rests. The arithmetic is the page's (`scroll.js`): a keypress says *what* moved, never *how much*, because only the page knows its own line height and viewport.

The same modifier settles the destination a hint (or an omnibar entry) has, without a mode switch — Shift is the same verb elsewhere in this window, Alt a window of its own:

| | this tab | new tab, this window | swarm window |
| --- | --- | --- | --- |
| hint | `s` | `S` | `Alt+s` |
| hint, background | — | `Alt+Shift+s` | `Alt+Shift+o` / `Alt+Shift+w` |
| omnibar | `o` | `O` | `Alt+o` |

Background hints are `hintTabBg` (`Alt+Shift+s`: a hidden tab in this window, no switch) and
`hintSwarmBg` (`Alt+Shift+o` / `Alt+Shift+w`: a swarm window created without taking focus from the
window the reader was in). The omnibar's background forms remain unbound.

Ctrl and Meta are never taken — a press carrying either is the page's or the compositor's, and the handler lets it through untouched. Alt is ours, because the strip needs keys no page may claim.

Single keys belong to the page (`s`, `d`, `e`, and the hint labels) — and to a text field above all: while the focused element takes text, the page keeps every key in this table, `Alt` included, and while a hint or omnibar session is open it keeps them too. A `d` that scrolls the page someone is typing into is the bug that rule exists to stop. The page reports the fact through `/editable` (the injected `editable.js`), and the browser process reads a flag instead of asking, because a pre-key event cannot wait for a renderer. While a field has the caret the page's bottom bar enters insert mode (`status { insertBg }`, green by default); `Esc` in the field blurs it and returns the bar to normal.

A key that carries no text — `Home`, `End`, the arrows, `Esc`, `Tab` — is not in the table at all: CEF reports it with character 0, so a row there would take every one of them on the way past, and what they do already (the browser's own scrolling, leaving a field — `editable.js` makes `Esc` release the caret — closing a find bar) is right.

Five keys name nothing skiff has, and each is unbound for a reason rather than by omission:

| key | why not |
| --- | --- |
| `t` | mudra's tag prompt: tags are the console's, and `a` is the way there. `t` for tiling is a different key and stays unbound until a tile can be laid out at all (ADR-0009) |
| `P` | mudra's uppercase page list: the open-page list is lowercase `p` (omnibar `pages`) |
| `b` | password fill: no page-side fill exists in skiff yet |
| `M` | back to a markdown document's source: `markdown.js` does not keep the frontmatter's url |
| `0`–`9` | the count prefix (`30g`): it needs a count that outlives one keypress |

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
