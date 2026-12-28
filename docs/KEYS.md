# skiff keys and configuration

The keymap is data (`crates/skiff-keys`): one declaration of default bindings read by the browser
process (key handling and its tests), the daemon (`/keymap`) and the page-side `?` overlay. Every
consumer describes the same bindings. Copied from mudra's `docs/KEYS.md`; the implementation moved
from a Chrome content script to CEF's pre-key handler and page-injected scripts, so the transport
notes are skiff's.

## What a key press goes through

CEF calls the browser process's `OnPreKeyEvent` before the page sees a key. Only `RAWKEYDOWN`
(the pre-IME press) is considered; `CHAR` is left to the page. The handler computes:

- `alt` from the event modifiers; `shift` is folded into the character (`Shift+z` arrives as `z` +
  `SHIFT_DOWN` on Linux, so lowercase ASCII is uppercased before lookup — that is why `Z`, `S`, `O`,
  `D`, `E`, `G` are plain table rows).
- **Ctrl and Meta are never taken**: a press carrying either is the page's or the compositor's.
- **Two claims stop the table**: a page session is open (hints, omnibar, help overlay — the
  `SESSION_OPEN` flag, cleared by the page's `/session_done`), or the focused element takes text (the
  `editable.js` report through `/editable`). Alt does not escape either claim: while a field is
  being typed into, the keyboard is the field's. While a field has the caret the bottom bar is in
  insert mode (`status { insertBg }`, green by default and configurable); `Esc` in the field blurs
  it, reports focus gone, and returns the bar to normal mode.

A key that carries no text (`Home`, `End`, arrows, `Esc`, `Tab`) arrives with character `0` and is not
in the table. `Esc` is handled by `editable.js` when a field has the caret (blur + normal mode);
otherwise what it already does (browser scrolling, closing an overlay) is right.

## Destinations: window instances

Hints (`s`) point at something already drawn; the omnibar (`o`) takes a name you type. A destination
defaults to **the window you are in**; a digit prefix selects another window instance (`0` = main,
`1..9` = sidecar N); `Alt+o` opens a new sidecar (ADR-0011). `t` is unbound:

| | this page / this window | new tab, this window | another window instance |
| --- | --- | --- | --- |
| hint | `s` | `S` | `<digit>s` (`0` = main, `1..9` = sidecar N) |
| hint, background | — | `Alt+s` | — |
| omnibar | `o` | `O` | `Alt+o` (new sidecar) |

The hint's destination decides its label case: `s` and `<digit>s` (and the default in-place hint)
draw **lowercase** labels; `S` and `Alt+s` draw **uppercase** labels because both open a new tab.
The key pool stays lowercase and either typed case selects a code. `hint { textUpper }` forces
capitals for every hint. `Alt+Shift+s` is retired.

`q`/`Q` are the omnibar's second pair of names (`a`/`A` were that pair for a day; the 2026-12-16
swap moved `a` to the index toggle and `Alt+a` to the console surface menu). `Alt+s`
(`hintTabBg`) adds a hidden tab in this window without switching to it; the omnibar has no background
forms bound yet.

A digit prefix names a window instance: bare `s` stays in the window it was pressed in; `0s` targets
main, `1s`–`9s` target sidecar N. While the digit waits, the status bar shows it to the left of the
page progress (background from `hintPrefixBg`), clearing when the digit is consumed or cancelled;
the wait is `hintPrefixTimeout` (default 3500 ms).
If the target is the current window the hint behaves as here; if it is another window the page opens
as a new tab there, raising that window, and sidecar N is created when it does not exist. A row in the index is moved to the named instance when it is already live in
another one (same instance: only focused). `Alt+digit` directly moves the current page to that
instance.

On a page that must not be navigated away from — the console (ADR-0006) or a pinned page — an
in-place hint or omnibar session is moved beside it: `s` and `S` both open a tab, and a digit-prefixed
hint to another instance opens there. A top-level link clicked in a pinned page also opens a new tab
instead of replacing the page; reload and `#fragment` jumps stay in place. An error page is an
exception to the pinned rule: while the error document is showing, `o` is the ordinary `open ` and
in-place navigation works; leaving it for a different address closes the pinned row (keeping its pin
and URL) and opens the new address as a row of its own.

## Default keys (all can be overridden by `keys { }`)

| key | command | behaviour |
| --- | --- | --- |
| `a` | `index` | toggle the index tab: from a page to the console, from the index back to the page that was showing |
| `Alt+a` | `indexSurfaces` | the console's surfaces in the omnibar, prefilled `console `, in fixed order (index, tag, event, extractor, adblock, modifier, profile, proxy, hook, setting, about) |
| `p` | `pages` | all open pages across windows in the omnibar, prefilled `pages `, most recently viewed first; a row shows the window instance (square = main, numbered corners = sidecar N) |
| `:` | `command` | the blank omnibar command line |
| `s` / `<digit>s` / `S` | `hint` / digit prefix / `hintTab` | hint here (or into instance `digit`) with lowercase labels / new tab here with uppercase labels |
| `Alt+s` | `hintTabBg` | hint into a background tab of this window with uppercase labels, without switching |
| `Alt+digit` | `moveTo` | move the current page to window instance `0` (main) or `N` (sidecar N) |
| `o` / `O` / `Alt+o` (`q` / `Q`) | `omnibar` / `omnibarTab` / `omnibarWindow` | omnibar prefilled `open `/`new ` aimed here / new tab / new sidecar window |
| `i` | `insert` | put the caret in the page's first text field |
| `?` | `help` | keymap overlay (`help.js` reads `/keymap`, shows effective keys by group) |
| `c` / `Alt+j` | `nextTab` | next tab, walking this window's tabs in MRU order (wrapping) |
| `x` / `Alt+k` | `prevTab` | previous tab, same MRU walk |
| `e` / `E` | `halfUp` / `pageUp` | scroll up half a viewport / a whole viewport |
| `d` / `D` / `Space` | `halfDown` / `pageDown` | scroll down half a viewport / a whole viewport (whole page keeps `scroll { overlapPercent }`, default 20%) |
| `k` / `j` | `lineUp` / `lineDown` | scroll one line up / down (`scroll { stepLines }`) |
| `h` / `l` | `columnLeft` / `columnRight` | scroll one column left / right |
| `g` / `G` | `top` / `bottom` | top / bottom of the page |
| `w` / `r` | `historyBack` / `historyForward` | back / forward in the page's own history |
| `f` | `reload` | reload (an error page retries the failed address — the remembered failed url, the address printed in the error document, or the pane's last tried address — including a pinned page's own error page) |
| `m` | `exportMd` | export the page as markdown (ADR-0008) |
| `M` | `openSource` | on a markdown document open in the reader (`file://*.md`), open the page its frontmatter's `url` names; a document without one flashes that it names no source |
| `b` | `fillPassword` | ask the extension host for this site's credentials (`skiff:fill_password`, e.g. the `rbw` guest) and fill the login form |
| `/` | `find` | find text in the page (skiff's injected status bar is skipped): type the query, then Enter enters selection mode where `n`/`p` move the native selection to the next/previous match and Enter accepts and closes; Esc closes and restores the initial selection and scroll position. On the index (`skiff://panel/`) `/` opens the index title filter instead: typing asks the daemon (`/ctx_pages { q }`, debounced) and the tree shows only pages whose title contains every query token (the address is not searched); query tokens are highlighted in the title. Tab or ↓ leaves the field for the results walk: `search.next` / `search.prev` (default `n`/`p`, configured in `search { }`) move the selected hit, Enter opens or focuses it in this window like `s` on an index row via `/open_in { url, page_id }` (instance omitted = this window; a live row is raised to its page, a closed row is opened and focused), and `/` or Esc returns to the field; Esc from typing clears and closes. While the field is edited, `n`/`p` are ordinary characters. Not in-page text find |
| `y` `y` / `y` `t` / `y` `m` | `yank` | copy the page's url / title / captured markdown storage path to the clipboard (`yy` copies the original url even in a markdown view) |
| `z` | `close` | close this tab and mark the page read; no-op on the console; the visible tab lands on its tree neighbour (an open sibling, else the open parent, else the parent's open sibling, with the open set picked by the next-then-previous strip rule); the last tab of a window closes the window with it |
| `Z` | `closeUnread` | close this tab and mark the page unread; the next tab follows the same tree landing rule, falling back to the index tab of the same window only when no page tab remains |
| `X` | `restoreClosed` | reopen the most recently closed page (in reverse close order; pressing again restores older ones, up to the last 32) |
| `Ctrl+i` | — | open this tab's DevTools in element-inspect mode (picker on); if its DevTools window is already open, focus that window instead. CEF associates DevTools per browser, so each tab/window's window is raised independently; fixed browser shortcut, not remapped by `keys { }` |

The plain key is the move a reader repeats; its shift form is the one taken when skipping ahead
(`e`/`E`, `d`/`D`, with `Space` as page-down's second spelling). The arithmetic is the page's
(`scroll.js`): a key press says what moved, never how much, because only the page knows its line
height and viewport. A page-scroll move leaves a page-break marker on the old boundary
(`scroll { markColor }`, default amber; hard edge 1px at the old boundary, gradient fading toward the
new content; full for 0.7s then fades over 0.42s).

`x`/`c` (and `Alt+j`/`Alt+k`) walk this window's tabs in **MRU order** — most recently viewed first,
unseen tabs in strip order, the console last; the walk does not promote the landing tab. `p` lists the
same order across windows.

Closing the visible tab (`z` or `Z`) consults the page tree (`/page_close_family` gives its parent
and its open siblings / the parent's open siblings): it prefers an open sibling, then the parent if
open, then an open sibling of the parent; candidates inside each set are chosen with the old
next-then-previous strip rule, and when no tree candidate is open the old tab-neighbour rule is the
fallback (the console/index is never a tree candidate). Closing a background tab leaves the active
tab unchanged.

## The omnibar

The omnibar is one field over `commandline.js` (command registry, parser, async completion,
preview, placeholder) with built-in commands:

- `open` / `new` — a typed address or a search (`browser { search }`); rows are typed text, live
  pages, and open history. `o`/`q` prefill `open `, `O`/`Q` and `Alt+o` prefill `new `; the
  destination is the key's destination.
- `console` — the console's surfaces in the fixed order; picking one switches the console tab and
  view. `Alt+a` prefills it.
- `pages` — the open pages across all windows, with the window-instance marker (square = main,
  numbered four corners = sidecar N); picking focuses the page and raises its window. `p` prefills it.
- `q` — close the current page (`/close_self`; refused on the console).
- `gh` and any top-level `commands { }` entry — a URL template with `{q}` filled URL-encoded, a
  description, placeholder and destination (`here` / `tab` / `sidecar`; `window` is accepted as a
  legacy spelling of `sidecar`).

Alt+digit takes the numbered row directly. A bare command name followed by Enter fills `name `.
The field is a plain `<input type="text" autocomplete="off">` placed by ratios (top third, half the
viewport wide, at most a third tall); the list scrolls inside the panel.

## Key sequences and the help overlay

`y` opens a one-key sequence and a small popup menu above the status bar listing the allowed next
keys and their descriptions (`y` copy url, `t` copy title, `m` copy markdown storage path); it waits
`sequence { timeout }` (default 1200 ms, flat config key `seqTimeout`). Esc, any other key, or the
timeout closes the menu; an unrelated key is then passed through as if the sequence never started.
In a rendered markdown view `yy` copies the original page url, not the internal `skiff://reader/`
address; `ym` copies the captured `index.md` path from `/page_md_info` (a page without captured
markdown shows `no markdown captured yet` instead). Copy goes through the browser process and the
desktop seam's native clipboard (`wl-copy`/`xclip`/`xsel` on Linux, `clip.exe` on Windows), so it
does not need the page's activation or a CSP-friendly page script; success or failure is shown in the
status bar (`copied url: …` / `copy failed`). The page-side hidden-textarea + `execCommand('copy')`
path is only the fallback when no native backend answers.

`?` shows the overlay from `/keymap`: a Vim-style SVG keyboard map whose keys are split into
base / Shift / Alt / Alt+Shift zones coloured by function group. `/keymap` carries a binding's
`sequence` items (the second keys after a sequence opener; `yank` has `yy`/`yt`/`ym`), so hovering the
`y` key keeps the whole keyboard in place and marks the sequence hint on it: the valid next keycaps
(`y`, `t`, `m` for `yank`) get a gold highlight ring; an opener key that is itself a valid next key
(here `yy`) keeps its normal label, and only an opener absent from its own sequence is grayed;
leaving the `y` key clears the marks. While the hint is active, hovering those keycaps shows the
sequence action (`yy — copy url`, `yt — copy title`, `ym — copy markdown path`) instead of the key's
normal binding; a key not in `sequence` shows no tooltip in that state. Selected-but-unlocked keys
have a silver ring; clicking pins them and switches the ring to gold (staying while the pointer is
anywhere in the keyboard area, and leaving the whole keyboard area clears it). Clicking again while
pinned unlocks — the silver selected ring remains only while the pointer stays on the opener key,
otherwise the hint clears. Below it is a borderless
two-column table of key -> function entries, paired by family on one line (e.g. next/previous tab,
line up/down); hovering an entry shows its detailed help in a tooltip and lights its keyboard zones,
hovering a zone lights the matching entry and shows the binding's tooltip. Each shortcut is a bordered
key chip; clicking a chip arms it (`press a key…`) and the next key combination switches that chip's
key through `/setting_set` (Esc cancels), while hovering an entry shows a `+` button on the right that
adds another shortcut to the same action (keeping the existing keys). Each group heading carries its
own `restore defaults` button (dropping that group's override keys), and the header's `restore
defaults` clears all overrides with `/setting_reset`. The synthetic Windows rows (`<digit>s`,
`Alt+digit`) are fixed and not editable. Every binding appears in its declared group order (Modes,
Tabs, Move, Page, plus the synthetic Windows rows). Esc or `?` closes it and reports `/session_done`.

## Configuration

Values live in KDL, merged in two layers, later wins:

    default.kdl (compiled into skiffd) ← ~/.config/skiff/config.kdl ← the store's overridden keys

`default.kdl` is the shipped factory floor (compiled into `skiffd` as `DEFAULT_CONFIG`); the store
holds everything the console edits at runtime; `config.kdl` is the **bootstrap override file** and
carries only `paths { data "<dir>" }` (where the data directory lives; empty = platform default)
and `server { port N | "off" }`. Any other top-level group in `config.kdl` is refused with a message
pointing at the store. There is no `local.kdl` layer. `/config` serves the merged result flattened
by key name (`hintOpacity`, `statusBg`, `stripWidth` …), pushed to every open window as
`/config_changed`. Editing the bootstrap file is a restart; the store is the live layer.

The store's config surface (settings, keybindings, modifiers, hooks, adblock, extractors) exports
and imports as sparse KDL: `/config_export` returns it, `/config_import {kdl, mode}` applies it
(`merge` replaces only named rows, `overwrite` clears the surface first; validation happens before
any write). The console's setting surface has export/import controls.

Named groups and flat keys (`config.rs::GROUP_TABLES`):

- `browser { search }` — the address-line search template (`browserSearch`); the proxy
  (`browserProxy`) is a store setting with **no default value** (empty/absent = direct) and applies
  to newly opened pages without restarting the browser process.
- `strip { width inset length corner gradient active }` — the page indicator gutter: one line at
  the left edge; ordinary page content is not shifted (the rail overlays the page's own margins; a
  page without enough left margin is handled by widening the window); the console's body `main.tree`
  pads its left by `calc(max(12, width + inset + 8) + 4)` px except the index, which keeps its
  original 4 px padding; the header stays full-bleed (no inset); `length` is the maximum height of one indicator (a group of N pages counts N times,
  capped); `corner` rounds ends; `gradient` paints chips from the page palette; `active` picks how
  the current page chip is marked, independent of gradient: `highlight` (default) is full opacity
  while the rest are half; `expand` keeps every chip at half opacity and marks the active one by
  shape alone — thicker by `inset` and flush on the page edge (no left gap). Width and inset here
  belong to the indicator only; the scrollbar has its own settings under `scroll`.
- `status { font height fg bg insertFg insertBg blur actions }` — the page's bottom bar (full-width
  when `actions true`, corner chip otherwise). `"auto"` computes black/white from the background's
  luminance; alpha lives in the colour. `insertBg` (green by default) paints the bar while a text
  field has focus; `Esc` in the field returns to normal mode.
- `hint { fg bg borderColor borderWidth blur chars hand fontSize opacity textUpper }` — hint labels (`chars` is the assignment pool in order; `hand` is `both`, `left` or `right` — `left`/`right` filters `chars` to keys physically on that US-QWERTY hand, preserving order; labels are lowercase for here/instance hints and uppercase for `S`/`Alt+s`; `textUpper` forces capitals for every hint).
- `console { bg fg panel chip line muted }` — the console's palette.
- `scroll { stepLines overlapPercent markColor scrollbarWidth scrollbarInset scrollbarColor }` — scroll keys,
  the page-break marker, and the page scrollbar: `scrollbarWidth` (4 px) and `scrollbarInset` (0 px
  gap from the window's right edge) are independent of the `strip { width inset }` page indicator;
  `scrollbarColor` is `grey` (default, translucent grey-black) or `page` (a contrasting tint derived
  from the page's captured background — the area-largest single colour in its headless capture —
  falling back to grey until a captured background exists).
- `command { bg fg opacity scrollbar }` — the omnibar and command-panel palette: `bg` is the hue (default gruvbox light yellow `oklch(0.956 0.055 96.2)`), `fg` the text colour, `opacity` the alpha, plus the candidate scrollbar width.
- `find { bg fg opacity }` — the in-page find bar's own palette, independent of the command panel (same defaults: gruvbox light yellow, dark text, 0.62 opacity). Find bar CSS reads `--skiff-find-bg`/`--skiff-find-fg` injected from these values.
- `search { next prev }` — the index search's results-walk keys (default `n` / `p`), live only after Tab/↓ moves the selection out of the search field. Values use the same key specs as `keys { }` (one ASCII glyph, optional `Alt+`/`Shift+`, `Space`). They stay out of the global keymap on purpose: `n` and `p` keep their ordinary meanings on pages.
- `progress { height colors }` — the page-load bar; one flat colour at a time, walking the stops.
- `sequence { timeout }` — milliseconds a sequence opener waits for its second key (flat key `seqTimeout`; drives both the browser deadline and the page menu's auto-hide).
- `title { thumbnails thumbWidth thumbQuality indent rowTagPath }` — hover preview and the page
  tree (`thumbWidth`/`thumbQuality` are daemon-side capture numbers).
- `actions { tagPath }` — console filter strip: whole tag path or leaf name.
- `rail { }` — reserved group for the console's rail switches.

Writing settings: `/setting_set`, `/setting_reset` (a group or one key), `/setting_ls`; the console's
settings page edits the same store rows, and `keybindings` is edited in the `?` overlay's key list
(click a key entry to arm it; the console has no separate keyboard-shortcuts surface). A write reloads the merged config and pushes
`/config_changed` to every registered window: console theme, rail geometry, hints, omnibar, scroll and
status bar all re-read without a reload.

Key bindings in the file use the `keys { }` group (child name = key, argument = command name):

```kdl
keys {
    u "pageUp"        // rebind: the action uses only its override keys
}
```

An overridden action uses its override keys instead of its defaults, so a rebind moves an action
rather than leaving both active. Only well-formed key specs count (ASCII, optional `Alt+` and `Shift+` prefixes, `Space` spelled out). `keybindings` merges per key across layers (an override in
`config.kdl` does not erase another key from `default.kdl`), and the store keeps `keybindings`
overrides as a JSON object keyed the same way.

`extract { }`, `pages { exclude }`, `commands { }` live in `default.kdl` as defaults; extraction
rules are also store rows (ns 15, see `docs/SCHEMA.md`). `server { port N }` configures the daemon's
loopback HTTP/JSON listener (`"off"` closes it) and belongs in `config.kdl` if a machine overrides it.

## Deliberately unbound

| key | why not |
| --- | --- |
| `P` | mudra's uppercase page list: the open-page list is lowercase `p` (omnibar `pages`) |
| `0`–`9` | a digit prefix is the window-instance selector (`1s` = hint into sidecar 1); `Alt+digit` moves the current page, and a bare digit waits for `s` (ADR-0011) |
