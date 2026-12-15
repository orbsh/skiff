// Skiff's strip, drawn as a rail (ADR-0006).
//
// Injected into every page like the hints, and for the same reason: CEF Views has no paint hook, so a
// page is the only surface skiff can draw on. The rail is therefore the page's own fixed overlay — the
// page is the chrome (ADR-0001) — which also means it cannot be knocked out of place by a layout: it is
// `position: fixed`, above everything, and every window that shows a page shows the strip.
//
// One **chip per tab**: a plain page is one chip of weight 1; a tiled tab is one group chip whose
// panes share it; the console is the tab-like group whose surfaces share it. The group counts as N
// pages of rail space (N = pages inside), but its chip is capped at the rail's maximum length.
// Separate tabs never merge, and the gap between chips is what says "another tab starts here".
//
// The chips are a group centred in the viewport, in the gutter's column at the left edge. `length` is the
// group's maximum total length: pages share what the gaps leave equally, and a group chip is N times a
// single page's share (never more than the maximum itself).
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

  // The smallest rail budget when the viewport itself is very short; the rail never gets taller
  // than `length`, this only keeps the arithmetic from going negative.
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

  // How tall each chip is, and how far apart they sit, in CSS pixels.
  //
  // `length` is the rail's maximum total length and the gap is `width` by default — the same number
  // the gutter already uses, so chips are separated by exactly the air the strip has from the window.
  // Pages share what the gaps leave equally; a group's chip is N × one page's share (N = pages inside
  // the group), capped at the original rail length so it can only shrink, never grow past the maximum.
  function metrics(chips) {
    const gap = css(cfg.width)
    const view = window.innerHeight || css(cfg.length)
    // No pages, no group: a division by zero here would only ever be read by a chip that does not
    // exist, but a NaN in a style string is a silent bug and a zero is not.
    if (chips.length < 1) return { gap, heights: [] }
    // `length` is the rail's maximum total length; chips can only shrink from there.
    const budget = Math.min(css(cfg.length), Math.max(css(MIN_CHIP), view - 2 * gap))
    // Every page inside a group counts as one unit: a tiled tab's panes, a console's surfaces, a
    // plain page. The pages share the space after gaps equally; a group's chip is weight × unit,
    // capped at the original rail length so a group can never grow past the configured maximum.
    const pages = chips.reduce((sum, chip) => sum + (chip.weight || 1), 0)
    const free = Math.max(0, budget - (chips.length - 1) * gap)
    const unit = pages > 0 ? free / pages : 0
    return {
      gap,
      heights: chips.map((chip) => Math.min(budget, (chip.weight || 1) * unit)),
    }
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
        // A tiled tab is one group: N panes share its chip, and count as N pages of rail space.
        chips.push({
          index: tab.index,
          pane: null,
          title: tab.title || '',
          colour: tab.colour || FALLBACK,
          active: !!tab.active,
          sections: null,
          view: '',
          weight: panes.length,
          kind: 'panes',
          parts: panes.map((pane) => ({
            name: pane.title || '',
            title: pane.title || '',
            colour: pane.colour || FALLBACK,
            active: !!pane.active,
            pane: pane.index,
          })),
        })
        continue
      }
      const sections = sections_of(tab)
      if (sections) {
        // The console is the tab-like group: its surfaces are its pages.
        chips.push({
          index: tab.index,
          pane: null,
          title: tab.title || '',
          colour: tab.colour || FALLBACK,
          active: !!tab.active,
          sections,
          view: tab.view || (tab.active ? window.__skiff_view || '' : ''),
          weight: sections.length,
          kind: 'sections',
          parts: sections,
        })
        continue
      }
      chips.push({
        index: tab.index,
        pane: null,
        title: tab.title || '',
        colour: tab.colour || FALLBACK,
        active: !!tab.active,
        sections: null,
        view: '',
        weight: 1,
        kind: null,
        parts: null,
      })
    }
    return chips
  }

  // A group's pages, inside its own chip: the chip stays one object, its interior carries one band
  // per page. The division is never dropped — an index that shows one colour is an index you cannot
  // tell from an ordinary page. What strength says is only which page is current, and only while
  // this tab is the one on screen: an inactive chip is dimmed as a whole by its own opacity.
  function subdivide(chip, el) {
    const parts = chip.parts || []
    el.style.display = 'flex'
    el.style.flexDirection = 'column'
    el.style.overflow = 'hidden'
    for (const part of parts) {
      const current = chip.kind === 'panes' ? !!part.active : part.name === chip.view
      const strength = chip.active && !current ? 0.5 : 1
      const sub = document.createElement('div')
      sub.className = '__skiff_chip_part'
      sub.style.cssText =
        `flex:1 1 0;min-height:0;background:${part.colour || FALLBACK};` +
        `opacity:${strength};transition:opacity 120ms ease`
      sub.title = chip.kind === 'panes' ? String(part.title || '') : String(part.name).toLowerCase()
      sub.addEventListener('mouseenter', () => {
        sub.style.opacity = '1'
      })
      sub.addEventListener('mouseleave', () => {
        sub.style.opacity = strength
      })
      sub.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        if (chip.kind === 'panes') {
          ask({ verb: '/rail_activate', index: chip.index, pane: part.pane })
        } else if (typeof window.__skiff_set_view === 'function') {
          window.__skiff_set_view(part.name)
          // The signal moves the page at once; the rail follows on the next turn of the loop.
          setTimeout(refresh, 60)
        }
      })
      el.appendChild(sub)
    }
  }

  function paint(tabs) {
    const chips = chips_of(tabs)
    const hitWidth = Math.max(HIT_WIDTH, css(cfg.inset) + css(cfg.width))
    host.style.left = '0px'
    host.style.width = hitWidth + 'px'
    const { gap, heights } = metrics(chips)
    group.style.width = hitWidth + 'px'
    // No flex gap: each chip's hit row owns half the gap above and below it, so the empty edge
    // between chips stays a trigger and the chip positions are unchanged.
    group.style.gap = '0px'
    group.replaceChildren()
    chips.forEach((chip, index) => {
      const height = heights[index]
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
      if (chip.parts && chip.parts.length > 1) subdivide(chip, el)
      row.appendChild(el)
      group.appendChild(row)
    })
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
