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
// Every number below is a **device** pixel, not a CSS pixel. On a 1.75× display a chip authored as 4 px
// CSS paints 7 physical pixels, and a "thin line" that arrives thicker than asked for is a bug the user
// sees and cannot name. So the division by `devicePixelRatio` happens exactly once, where a design number
// becomes a CSS length (`css`), and the floor is a device number too, so "8 px" means the same amount of
// screen on any display.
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
  const cfg = { width: 8, inset: 4, length: 120, corner: 'round' }

  // A page that has not reported a colour yet is grey, never invisible.
  const FALLBACK = '#8a919b'

  // The floor a chip shrinks to, in device pixels. Below this two chips read as one fat line, which is
  // the thing this model exists to avoid.
  const MIN_CHIP = 8

  // Device pixels to CSS pixels, in one place. The config's four numbers (`strip { width inset length
  // corner }`) are quantities of screen, so each of them — and the gap that derives from `width`, and the
  // radius that derives from it — is divided here and nowhere else. Read on every paint rather than
  // captured once, so a window dragged to a denser display is redrawn at the right thickness on the next
  // poke instead of staying wrong until it is reloaded.
  const ratio = () => window.devicePixelRatio || 1
  const css = (device) => device / ratio()

  let seq = 0
  const pending = new Map()
  // Answers arrive through the channel's registry (see ipc.rs): the console parks promises of its own
  // and so does the rail, and neither owns the channel.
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
      const id = ++seq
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

  // The ends, in device pixels as well: a 4 px chip's radius is 1 device px, which is a rounding at 4 px
  // and must not silently become a different one at 7.
  const radius = () =>
    cfg.corner === 'square' ? '0' : css(Math.max(1, Math.round(cfg.width / 3))) + 'px'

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
  // chips — they are the colour of the inside of the console's chip, and only the page you are looking at
  // can be asked what its surfaces are.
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
          })
        }
        continue
      }
      const sections =
        tab.active && Array.isArray(window.__skiff_sections) && window.__skiff_sections.length > 1
          ? window.__skiff_sections
          : null
      chips.push({
        index: tab.index,
        pane: null,
        title: tab.title || '',
        colour: tab.colour || FALLBACK,
        active: !!tab.active,
        sections,
      })
    }
    return chips
  }

  // A page's surfaces, inside its own chip: the chip stays one object, its interior carries the section
  // colours. Only the current surface is at full strength.
  function subdivide(chip, parts) {
    chip.style.display = 'flex'
    chip.style.flexDirection = 'column'
    chip.style.overflow = 'hidden'
    const current = window.__skiff_view
    for (const part of parts) {
      const active = part.name === current
      const sub = document.createElement('div')
      sub.className = '__skiff_chip_part'
      sub.style.cssText =
        `flex:1 1 0;min-height:0;background:${part.colour || FALLBACK};` +
        `opacity:${active ? 1 : 0.5};transition:opacity 120ms ease`
      // The name, lowercase: a chip is too thin to show anything else.
      sub.title = String(part.name).toLowerCase()
      sub.addEventListener('mouseenter', () => {
        sub.style.opacity = '1'
      })
      sub.addEventListener('mouseleave', () => {
        sub.style.opacity = active ? '1' : '0.5'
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
    host.style.left = css(cfg.inset) + 'px'
    const { gap, height } = metrics(chips.length)
    group.style.width = css(cfg.width) + 'px'
    group.style.gap = gap + 'px'
    group.replaceChildren()
    for (const chip of chips) {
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
      el.title = chip.title
      el.addEventListener('mouseenter', () => {
        el.style.opacity = '1'
      })
      el.addEventListener('mouseleave', () => {
        el.style.opacity = chip.active ? '1' : '0.5'
      })
      el.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        const request = { verb: '/rail_activate', index: chip.index }
        // A pane chip names its pane: two chips of one tab are two panes of it.
        if (chip.pane !== null) request.pane = chip.pane
        ask(request)
      })
      if (chip.sections) subdivide(el, chip.sections)
      group.appendChild(el)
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
