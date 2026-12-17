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
// never split it into several chips. Hovering a chip shows its title and, when the page has a captured
// thumbnail or one can be rendered, a small preview to the right of the gutter. With
// `strip { gradient true }` a chip is painted from the page's captured palette sidecar instead of one
// solid colour; the palette is optional and absent until a capture has run.
(() => {
  if (window.__skiff_rail) return

  // Geometry defaults from ADR-0006; `/rail_state` carries the config's overrides when they are set.
  // Width and inset are the gutter's numbers: the scrollbar wears the same two (`stripWidth`,
  // `stripInset`), because they are one strip seen twice. `corner` is the indicator's own — a one-line
  // scrollbar has no cap to shape — and it now shapes each chip's ends instead of the bar's two.
  const cfg = { width: 4, inset: 0, length: 120, corner: false, gradient: false, active: "highlight" }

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
  // Palette sidecars (`/page_palette`) and hover thumbnails (`/thumb`, falling back to `/shot`) are
  // looked up by page id, lazily and only when the reader's config asks for a gradient / hovers a
  // chip. The page-free rail still works with no sidecar: the chip keeps its solid colour.
  const palettes = new Map()
  const palettesAt = new Map()
  const palettePending = new Set()
  const thumbCache = new Map()
  const thumbPending = new Map()
  let lastTabs = []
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
    if (chips.length < 1) return { gap, heights: [] }
    const pages = chips.reduce((sum, chip) => sum + (chip.weight || 1), 0)
    const view = window.innerHeight
    // A hidden or not-yet-laid-out view reports innerHeight 0. Treating `length` (120) as the viewport
    // height shrinks every chip to a few pixels ("a dot"); while the height is unknown, paint full
    // length and let the resize/poke refresh settle the exact shares once the view has a size.
    if (!(view > 0)) {
      return {
        gap,
        heights: chips.map((chip) => Math.min(max, (chip.weight || 1) * max)),
      }
    }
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
          page_id: tab.page_id || 0,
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
            page_id: pane.page_id || 0,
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
          page_id: tab.page_id || 0,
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
        page_id: tab.page_id || 0,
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

  // A palette is [{hex, share}]. The gradient follows the share order, each colour taking its slice
  // of the chip; one colour stays solid, an absent palette keeps the page's own reported colour.
  function paintColour(el, colour, pageId) {
    const colours = cfg.gradient && pageId ? palettes.get(pageId) : null
    if (!colours || colours.length < 1) {
      el.style.background = colour || FALLBACK
      return
    }
    if (colours.length === 1) {
      el.style.background = colours[0].hex || colour || FALLBACK
      return
    }
    const total = colours.reduce((sum, c) => sum + (Number(c.share) || 0), 0) || 1
    let at = 0
    const stops = colours.map((c) => {
      const start = (at / total) * 100
      at += Number(c.share) || 0
      const end = (at / total) * 100
      return `${c.hex} ${start.toFixed(1)}% ${end.toFixed(1)}%`
    })
    el.style.background = `linear-gradient(to bottom, ${stops.join(', ')})`
  }

  function ensurePalette(pageId) {
    if (!cfg.gradient || !pageId) return
    const last = palettesAt.get(pageId) || 0
    const cached = palettes.get(pageId)
    if (cached && (cached.length > 0 || Date.now() - last < 15000)) return
    if (palettePending.has(pageId)) return
    palettePending.add(pageId)
    ask({ verb: '/page_palette', page_id: pageId }).then((answer) => {
      palettePending.delete(pageId)
      const colours = answer && answer.ok && Array.isArray(answer.colors) ? answer.colors : []
      palettes.set(pageId, colours)
      palettesAt.set(pageId, Date.now())
      if (cfg.gradient && lastTabs.length) paint(lastTabs)
    })
  }

  // Hover thumbnail: a fixed layer to the right of the gutter, pointer-events none. It asks `/thumb`
  // first (an already captured file); only if that is empty does it ask `/shot`, which may render the
  // page once in the browser process — no visible window, the same session as the tabs.
  const thumbHost = document.createElement('div')
  thumbHost.id = '__skiff_rail_thumb'
  thumbHost.style.cssText =
    'position:fixed;z-index:2147483647;display:none;pointer-events:none;width:180px;' +
    'background:rgba(20,20,20,0.88);color:#f2f2f2;border-radius:6px;overflow:hidden;' +
    'box-shadow:0 6px 24px rgba(0,0,0,0.35);font:12px/1.3 sans-serif'
  const thumbImg = document.createElement('img')
  thumbImg.style.cssText = 'display:none;width:100%;height:auto;block-size:auto'
  const thumbCap = document.createElement('div')
  // The title below the preview is the full title: wrap it, never truncate it. No native title
  // tooltip is put on the rail rows/parts either — the preview is the one title card.
  thumbCap.style.cssText =
    'padding:4px 6px;white-space:normal;overflow-wrap:anywhere;line-height:1.35;text-align:left'
  thumbHost.append(thumbImg, thumbCap)
  let thumbSeq = 0
  let thumbAnchor = null
  function placeThumb() {
    if (!thumbAnchor) return
    const r = thumbAnchor.getBoundingClientRect()
    const w = thumbHost.offsetWidth || 180
    const h = thumbHost.offsetHeight || 0
    thumbHost.style.left = css(cfg.inset) + css(cfg.width) + 10 + 'px'
    thumbHost.style.top = Math.max(6, Math.min(r.top + r.height / 2 - h / 2, window.innerHeight - h - 6)) + 'px'
    void w
  }
  function loadThumb(pageId) {
    if (thumbCache.has(pageId)) return Promise.resolve(thumbCache.get(pageId))
    if (thumbPending.has(pageId)) return thumbPending.get(pageId)
    const p = ask({ verb: '/thumb', page_id: pageId })
      .then((answer) => {
        let data = (answer && answer.ok && answer.data) || ''
        if (!data) {
          // `/shot` no longer renders under the daemon's lock: it kicks a background capture and
          // answers not-ready. Ask again once shortly after the capture can have written the file.
          return ask({ verb: '/shot', page_id: pageId })
            .then((shot) => (shot && shot.ok && shot.data) || '')
            .then((shotData) => {
              if (shotData) return shotData
              return new Promise((resolve) => setTimeout(() => resolve(), 1200)).then(() =>
                ask({ verb: '/thumb', page_id: pageId }).then((again) => (again && again.ok && again.data) || '')
              )
            })
        }
        return data
      })
      .catch(() => '')
      .then((data) => {
        thumbPending.delete(pageId)
        // Never cache an empty answer: it is "not captured yet", not a property of the page.
        if (data) thumbCache.set(pageId, data)
        return data || ''
      })
    thumbPending.set(pageId, p)
    return p
  }
  function showThumb(pageId, title, anchor) {
    if (!pageId && !title) {
      hideThumb()
      return
    }
    thumbAnchor = anchor
    const seq = ++thumbSeq
    thumbHost.style.display = 'block'
    thumbCap.textContent = title || ''
    const cached = pageId ? thumbCache.get(pageId) : undefined
    if (cached) {
      thumbImg.src = cached
      thumbImg.style.display = 'block'
    } else {
      thumbImg.style.display = 'none'
      thumbImg.removeAttribute('src')
    }
    placeThumb()
    if (pageId && cached === undefined) {
      loadThumb(pageId).then((data) => {
        if (seq !== thumbSeq || !thumbAnchor) return
        if (data) {
          thumbImg.src = data
          thumbImg.style.display = 'block'
        }
        placeThumb()
      })
    }
  }
  function hideThumb() {
    thumbSeq++
    thumbAnchor = null
    thumbHost.style.display = 'none'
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
      const cur = node.chip
      if (cur) showThumb(cur.page_id, cur.title || '', row)
    })
    row.addEventListener('mouseleave', () => {
      const expand = cfg.active === "expand" || cfg.active === "extend"
      el.style.opacity = String(node.chip && !expand && node.chip.active ? '1' : '0.5')
      hideThumb()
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
          const cur = node.chip
          const part = cur && (cur.parts || [])[j]
          if (part) showThumb(part.page_id, part.title || part.name || '', sub)
        })
        sub.addEventListener('mouseleave', () => {
          sub.style.opacity = String(node.strengths[j] ?? 1)
          hideThumb()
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
    if (cfg.gradient) {
      ensurePalette(chip.page_id)
      ;(chip.parts || []).forEach((part) => ensurePalette(part.page_id))
    }
    row.removeAttribute('title')
    // `active` chooses how the active chip is told apart from the rest, independent of gradient:
    // highlight = active at full opacity vs the rest half; expand = every chip stays half (hover
    // still full), and the active one is told apart by shape alone: flush on the page edge,
    // thicker by the inset (takes the left gap, keeping the right edge in line).
    const expand = cfg.active === "expand" || cfg.active === "extend"
    const flush = expand && chip.active
    const pad = flush ? 0 : css(cfg.inset)
    const thickness = css(cfg.width + (flush ? cfg.inset : 0))
    row.style.cssText =
      `flex:0 0 auto;box-sizing:border-box;width:100%;height:${css(height + gap)}px;` +
      `padding-left:${pad}px;display:flex;align-items:center;pointer-events:auto`
    // A solid block, no outline: the active chip is at full strength and the rest are the same colour
    // at half — a carousel's dots, not a hollow frame. The chip's own ends, because it is one object.
    el.style.flex = '0 0 auto'
    el.style.boxSizing = 'border-box'
    el.style.width = thickness + 'px'
    el.style.height = height + 'px'
    paintColour(el, chip.colour, chip.page_id)
    const lit = row.matches(':hover') || (!expand && chip.active)
    el.style.opacity = String(lit ? 1 : 0.5)
    el.style.borderRadius = radius()
    el.style.transition = 'opacity 120ms ease'
    const parts = chip.parts || []
    if (parts.length > 1) {
      parts.forEach((part, j) => {
        const sub = node.subs[j]
        if (!sub) return
        const current = chip.kind === 'panes' ? !!part.active : part.name === chip.view
        const strength = expand ? 1 : chip.active && !current ? 0.5 : 1
        node.strengths[j] = strength
        sub.style.flex = '1 1 0'
        sub.style.minHeight = '0'
        paintColour(sub, part.colour || FALLBACK, part.page_id)
        sub.style.opacity = String(sub.matches(':hover') ? 1 : strength)
        sub.style.transition = 'opacity 120ms ease'
        sub.removeAttribute('title')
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
    lastTabs = state.tabs || []
    paint(lastTabs)
  }

  // The browser process pokes the active page; the slow timer is a floor, not the mechanism.
  window.__skiff_rail_poke = refresh
  window.__skiff_rail = true

  const mount = () => {
    document.documentElement.appendChild(host)
    ;(document.body || document.documentElement).appendChild(thumbHost)
    refresh()
    // A tab created hidden has no viewport yet; its view gets its bounds when first shown, which
    // fires resize. Recompute then instead of waiting for the 5 s floor with the hidden 0 height.
    window.addEventListener('resize', refresh)
    setInterval(refresh, 5000)
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mount, { once: true })
  } else {
    mount()
  }
})()
