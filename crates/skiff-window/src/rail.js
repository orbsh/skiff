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
// maximum height of one indicator: a single-page chip shrinks when the window is short so pages share the
// space; a group chip is N times a single page (N = pages inside), capped at that maximum.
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

  // The hit column starts at the page edge and ends at the chip's outer edge: the visible inset gap
  // between the indicator and the page edge is air only to the eye — the pointer still hits the chip.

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
  // `length` is the maximum height of one indicator, not a total budget: no chip (group included)
  // can be taller than it. When the viewport is short, a single-page height `unit` shrinks so every
  // page unit fits; a group's chip is `min(length, N × unit)` — N times a normal tab, capped at the
  // maximum. Shrinking counts a group by its internal page count and ignores the gap differences.
  function metrics(chips) {
    const gap = css(cfg.width)
    const max = css(cfg.length)
    const view = window.innerHeight || max
    if (chips.length < 1) return { gap, heights: [] }
    const pages = chips.reduce((sum, chip) => sum + (chip.weight || 1), 0)
    // Leave the edge and the gaps between chips out of the page space; pages themselves share what
    // is left, with a group counting as its internal page count (gap differences ignored).
    const space = Math.max(0, view - (chips.length + 1) * gap)
    const unit = pages > 0 ? Math.min(max, space / pages) : max
    return {
      gap,
      heights: chips.map((chip) => Math.min(max, (chip.weight || 1) * unit)),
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

  // Stable chip nodes: switching tabs changes active flags and sometimes a colour or view, but the
  // row list itself is the same. Rebuilding it on every poke made the rail flash when the reader moved
  // from the index to another page, so the DOM is rebuilt only when its structure changes (a tab added
  // or removed, or a group's pane/section count changed); otherwise every field is updated in place.
  let nodes = []
  let lastStructure = ''

  function structure_of(chips) {
    return chips
      .map((chip) => `${chip.kind || 'page'}:${chip.index}:${chip.parts ? chip.parts.length : 0}`)
      .join('|')
  }

  function buildNode(chip) {
    const node = { chip, row: null, el: null, subs: [], strengths: [] }
    const row = document.createElement('div')
    row.className = '__skiff_chip_hit'
    const el = document.createElement('div')
    el.className = '__skiff_chip'
    row.appendChild(el)
    node.row = row
    node.el = el
    row.addEventListener('mouseenter', () => {
      el.style.opacity = '1'
    })
    row.addEventListener('mouseleave', () => {
      el.style.opacity = node.chip && node.chip.active ? '1' : '0.5'
    })
    row.addEventListener('mousedown', (event) => {
      event.preventDefault()
      event.stopPropagation()
      const current = node.chip
      if (!current) return
      const request = { verb: '/rail_activate', index: current.index }
      if (current.pane !== null) request.pane = current.pane
      ask(request)
    })
    const parts = (chip && chip.parts) || []
    if (parts.length > 1) {
      el.style.display = 'flex'
      el.style.flexDirection = 'column'
      el.style.overflow = 'hidden'
      parts.forEach((_, j) => {
        const sub = document.createElement('div')
        sub.className = '__skiff_chip_part'
        sub.addEventListener('mouseenter', () => {
          sub.style.opacity = '1'
        })
        sub.addEventListener('mouseleave', () => {
          sub.style.opacity = String(node.strengths[j] ?? 1)
        })
        sub.addEventListener('mousedown', (event) => {
          event.preventDefault()
          event.stopPropagation()
          const current = node.chip
          if (!current) return
          const part = (current.parts || [])[j]
          if (!part) return
          if (current.kind === 'panes') {
            ask({ verb: '/rail_activate', index: current.index, pane: part.pane })
          } else if (typeof window.__skiff_set_view === 'function') {
            window.__skiff_set_view(part.name)
            // The signal moves the page at once; the rail follows on the next turn of the loop.
            setTimeout(refresh, 60)
          }
        })
        el.appendChild(sub)
        node.subs.push(sub)
      })
    }
    return node
  }

  function updateNode(node, chip, height, gap) {
    node.chip = chip
    const row = node.row
    const el = node.el
    row.title = chip.title
    row.style.cssText =
      `flex:0 0 auto;box-sizing:border-box;width:100%;height:${css(height + gap)}px;` +
      `padding-left:${css(cfg.inset)}px;display:flex;align-items:center;pointer-events:auto`
    // A solid block, no outline: the active chip is at full strength and the rest are the same colour
    // at half — a carousel's dots, not a hollow frame. The chip's own ends, because it is one object.
    el.style.flex = '0 0 auto'
    el.style.boxSizing = 'border-box'
    el.style.width = css(cfg.width) + 'px'
    el.style.height = height + 'px'
    el.style.background = chip.colour
    el.style.opacity = String(chip.active || row.matches(':hover') ? 1 : 0.5)
    el.style.borderRadius = radius()
    el.style.transition = 'opacity 120ms ease'
    const parts = chip.parts || []
    if (parts.length > 1) {
      parts.forEach((part, j) => {
        const sub = node.subs[j]
        if (!sub) return
        const current = chip.kind === 'panes' ? !!part.active : part.name === chip.view
        const strength = chip.active && !current ? 0.5 : 1
        node.strengths[j] = strength
        sub.style.flex = '1 1 0'
        sub.style.minHeight = '0'
        sub.style.background = part.colour || FALLBACK
        sub.style.opacity = String(sub.matches(':hover') ? 1 : strength)
        sub.style.transition = 'opacity 120ms ease'
        sub.title = chip.kind === 'panes' ? String(part.title || '') : String(part.name).toLowerCase()
      })
    }
  }

  function paint(tabs) {
    const chips = chips_of(tabs)
    const hitWidth = css(cfg.inset) + css(cfg.width)
    host.style.left = '0px'
    host.style.width = hitWidth + 'px'
    // The console (and only the console) pads its content past the strip; the blank column is the
    // console's own background. Ordinary pages leave it untouched — inset pages would read as a tab
    // bar, and a foreign blank strip could mismatch their background.
    document.documentElement.style.setProperty(
      '--skiff-rail-clear',
      Math.max(12, hitWidth + 8) + 'px'
    )
    const { gap, heights } = metrics(chips)
    group.style.width = hitWidth + 'px'
    // No flex gap: each chip's hit row owns half the gap above and below it, so the empty edge
    // between chips stays a trigger and the chip positions are unchanged.
    group.style.gap = '0px'
    const structure = structure_of(chips)
    if (structure !== lastStructure) {
      group.replaceChildren()
      nodes = chips.map((chip) => {
        const node = buildNode(chip)
        group.appendChild(node.row)
        return node
      })
      lastStructure = structure
    }
    chips.forEach((chip, index) => {
      if (nodes[index]) updateNode(nodes[index], chip, heights[index], gap)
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
