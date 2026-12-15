// Skiff's strip, drawn as a rail (ADR-0006).
//
// Injected into every page like the hints, and for the same reason: CEF Views has no paint hook, so a
// page is the only surface skiff can draw on. The rail is therefore the page's own fixed overlay — the
// page is the chrome (ADR-0001) — which also means it cannot be knocked out of place by a layout: it is
// `position: fixed`, above everything, and every window that shows a page shows the strip.
//
// One **chip per page**, never one bar for all of them. A bar divided into bands reads as one continuous
// strip: run the page colours together and you cannot see where one page ends and the next begins, which
// is the one question the indicator exists to answer. So each page is its own filled block with its own
// ends, and the gap between blocks is what says "another page starts here". A tab that holds several
// tiled pages contributes one chip per pane — the panes are pages side by side — and the console is a
// tab like any other and gets its own chip like any other.
//
// The chips are a group centred in the viewport, in the gutter's column at the left edge. `length` is the
// group's budget, not a promise: with many pages the chips shrink until they hit a floor (a chip thinner
// than 8 px is a speck, not a mark), and the group then grows rather than truncating a chip or dropping
// one. The gap is never sacrificed — a gap is the separation this whole model is built on.
//
// Every number below is a **logical** pixel — a CSS pixel, which is what a person means when they say
// "four". A setting whose meaning changes with the display's scale factor asks its owner to know their
// monitor's DPI, which is not a thing a browser should ask. So nothing here divides anything.
//
// A page's own surfaces (`__skiff_sections`, written by the console) colour the inside of its chip; they
// never split it into several chips. Hovering a chip names it. A thumbnail belongs to the *window* (in
// tiled mode, hovering shows the whole window with the title of the tile under the cursor), so it is not
// drawn here.
(() => {
  if (window.__skiff_rail) return

  // Geometry defaults from ADR-0006; `/rail_state` carries the config's overrides when they are set.
  // Width and inset are the gutter's numbers: the scrollbar wears the same two (`stripWidth`,
  // `stripInset`), because they are one strip seen twice. `corner` is the indicator's own — a one-line
  // scrollbar has no cap to shape — and it now shapes each chip's ends instead of the bar's two.
  const cfg = { width: 4, inset: 0, length: 120, corner: false }

  // A page that has not reported a colour yet is grey, never invisible.
  const FALLBACK = '#8a919b'

  // The floor a chip shrinks to. Below this two chips read as one fat line, which is the thing this
  // model exists to avoid.
  const MIN_CHIP = 8

  // The hit column starts at the page edge and reaches at least this far in, so the indicator is not
  // a 4 px target: the inset gap, the chip and the empty strip beside it all answer the pointer.
  const HIT_WIDTH = 16

  // The config's numbers (`strip { width inset length }`) are **logical pixels** — what the reader
  // typed is what the reader sees. `corner` is a boolean switch (true rounds the ends, false is
  // square) rather than a word. A setting that means a different thickness on a different monitor —
  // that asks its owner to know their display's scale factor — is a setting that is wrong. CSS pixels are
  // already logical, so nothing here divides anything.
  const css = (n) => n

  const pending = new Map()
  // Answers arrive through the channel's registry (see ipc.rs): the console parks promises of its own
  // and so does the rail, and neither owns the channel — nor its id counter. A consumer that counted
  // from 1 of its own settled the console's `/ctx_pages` with this one's `/rail_state`.
  if (window.__skiff_on_answer) {
    window.__skiff_on_answer((id, answer) => {
      const settle = pending.get(id)
      if (!settle) return
      pending.delete(id)
      settle(answer)
    })
  }
  const ask = (request) =>
    new Promise((resolve) => {
      if (!window.__skiff_invoke) {
        resolve(null)
        return
      }
      const id = window.__skiff_id()
      pending.set(id, resolve)
      window.__skiff_invoke(id, JSON.stringify(request))
    })

  const host = document.createElement('div')
  host.id = '__skiff_rail'
  host.style.cssText =
    'position:fixed;top:0;bottom:0;z-index:2147483646;display:flex;' +
    'flex-direction:column;align-items:center;justify-content:center;pointer-events:none'

  // The group: the chips and the gaps between them. Its own box is the column, so the gap is one number
  // and every chip is exactly as wide as the gutter.
  const group = document.createElement('div')
  group.id = '__skiff_rail_group'
  group.style.cssText = 'display:flex;flex-direction:column;pointer-events:auto'
  host.appendChild(group)

  // The ends, in logical pixels as well: a 4 px chip's radius is 1 px, which is a rounding at 4 px
  // and must not silently become a different one at 7.
  const radius = () =>
    cfg.corner === true ? css(Math.max(1, Math.round(cfg.width / 3))) + 'px' : '0'

  // How tall one chip is, and how far apart they sit, in CSS pixels.
  //
  // `length` is the group's budget and the gap is `width` by default — the same number the gutter already
  // uses, so chips are separated by exactly the air the strip has from the window. Chips share what the
  // gaps leave; when that share falls under the floor the group grows instead, because a short viewport
  // is not a reason to merge two pages into one mark.
  function metrics(count) {
    const gap = css(cfg.width)
    const view = window.innerHeight || css(cfg.length)
    // No pages, no group: a division by zero here would only ever be read by a chip that does not exist,
    // but a NaN in a style string is a silent bug and a zero is not.
    if (count < 1) return { gap, height: 0 }
    // Keep the group off both edges of the viewport, so a full rail still looks like a rail.
    const budget = Math.min(css(cfg.length), Math.max(css(MIN_CHIP), view - 2 * gap))
    const even = (budget - (count - 1) * gap) / count
    return { gap, height: Math.max(css(MIN_CHIP), even) }
  }

  // One chip per page: a tab with n panes is n pages, a tab with one pane is the tab. Sections are not
  // chips — they are the colour of the inside of the console's chip.
  //
  // The interior is drawn in **every** tab's rail, not only the console's own: the console publishes its
  // list to the browser process, which hands it back inside `/rail_state`, so the copy is the same
  // wherever the strip is drawn. A chip whose page holds several surfaces has to read as several colours
  // even while another tab is on screen — that is the whole reason the chip is subdivided.
  function sections_of(tab) {
    if (Array.isArray(tab.sections) && tab.sections.length > 1) return tab.sections
    // Before the report has landed, the console's own page still has the list in its own global.
    if (
      tab.active &&
      Array.isArray(window.__skiff_sections) &&
      window.__skiff_sections.length > 1
    ) {
      return window.__skiff_sections
    }
    return null
  }

  function chips_of(tabs) {
    const chips = []
    for (const tab of tabs) {
      const panes = Array.isArray(tab.panes) ? tab.panes : []
      if (panes.length > 1) {
        for (const pane of panes) {
          chips.push({
            index: tab.index,
            pane: pane.index,
            title: pane.title || '',
            colour: pane.colour || FALLBACK,
            active: !!pane.active,
            sections: null,
            view: '',
          })
        }
        continue
      }
      chips.push({
        index: tab.index,
        pane: null,
        title: tab.title || '',
        colour: tab.colour || FALLBACK,
        active: !!tab.active,
        sections: sections_of(tab),
        view: tab.view || (tab.active ? window.__skiff_view || '' : ''),
      })
    }
    return chips
  }

  // A page's surfaces, inside its own chip: the chip stays one object, its interior carries the section
  // colours. The division is never dropped — an index that shows one colour is an index you cannot tell
  // from an ordinary page. What strength says is only which surface is current, and only while this tab
  // is the one on screen: an inactive chip is dimmed as a whole by its own opacity, and its parts keep
  // their colours so the interior still reads.
  function subdivide(chip, parts, view, active) {
    chip.style.display = 'flex'
    chip.style.flexDirection = 'column'
    chip.style.overflow = 'hidden'
    for (const part of parts) {
      const current = part.name === view
      const strength = active && !current ? 0.5 : 1
      const sub = document.createElement('div')
      sub.className = '__skiff_chip_part'
      sub.style.cssText =
        `flex:1 1 0;min-height:0;background:${part.colour || FALLBACK};` +
        `opacity:${strength};transition:opacity 120ms ease`
      // The name, lowercase: a chip is too thin to show anything else.
      sub.title = String(part.name).toLowerCase()
      sub.addEventListener('mouseenter', () => {
        sub.style.opacity = '1'
      })
      sub.addEventListener('mouseleave', () => {
        sub.style.opacity = strength
      })
      sub.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        if (typeof window.__skiff_set_view === 'function') {
          window.__skiff_set_view(part.name)
          // The signal moves the page at once; the rail follows on the next turn of the loop.
          setTimeout(refresh, 60)
        }
      })
      chip.appendChild(sub)
    }
  }

  function paint(tabs) {
    const chips = chips_of(tabs)
    const hitWidth = Math.max(HIT_WIDTH, css(cfg.inset) + css(cfg.width))
    host.style.left = '0px'
    host.style.width = hitWidth + 'px'
    const { gap, height } = metrics(chips.length)
    group.style.width = hitWidth + 'px'
    // No flex gap: each chip's hit row owns half the gap above and below it, so the empty edge
    // between chips stays a trigger and the chip positions are unchanged.
    group.style.gap = '0px'
    group.replaceChildren()
    for (const chip of chips) {
      const row = document.createElement('div')
      row.className = '__skiff_chip_hit'
      row.style.cssText =
        `flex:0 0 auto;box-sizing:border-box;width:100%;height:${css(height + gap)}px;` +
        `padding-left:${css(cfg.inset)}px;display:flex;align-items:center;pointer-events:auto`
      const el = document.createElement('div')
      el.className = '__skiff_chip'
      // A solid block, no outline: the active chip is at full strength and the rest are the same colour
      // at half — a carousel's dots, not a hollow frame. The chip's own ends, because it is one object.
      el.style.cssText =
        `flex:0 0 auto;box-sizing:border-box;width:${css(cfg.width)}px;height:${height}px;` +
        `background:${chip.colour};opacity:${chip.active ? 1 : 0.5};` +
        `border-radius:${radius()};transition:opacity 120ms ease`
      // The name, not a picture: a four-pixel chip cannot show a page, and the tooltip is where "which
      // page" is answered precisely.
      row.title = chip.title
      row.addEventListener('mouseenter', () => {
        el.style.opacity = '1'
      })
      row.addEventListener('mouseleave', () => {
        el.style.opacity = chip.active ? '1' : '0.5'
      })
      row.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        const request = { verb: '/rail_activate', index: chip.index }
        // A pane chip names its pane: two chips of one tab are two panes of it.
        if (chip.pane !== null) request.pane = chip.pane
        ask(request)
      })
      if (chip.sections) subdivide(el, chip.sections, chip.view, chip.active)
      row.appendChild(el)
      group.appendChild(row)
    }
  }

  async function refresh() {
    const state = await ask({ verb: '/rail_state' })
    if (!state || !state.ok) return
    if (state.geometry) Object.assign(cfg, state.geometry)
    paint(state.tabs || [])
  }

  // The browser process pokes the active page; the slow timer is a floor, not the mechanism.
  window.__skiff_rail_poke = refresh
  window.__skiff_rail = true

  const mount = () => {
    document.documentElement.appendChild(host)
    refresh()
    setInterval(refresh, 5000)
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mount, { once: true })
  } else {
    mount()
  }
})()
