// Skiff's strip, drawn as a rail (ADR-0006).
//
// Injected into every page like the hints, and for the same reason: CEF Views has no paint hook, so a
// page is the only surface skiff can draw on. The rail is therefore the page's own fixed overlay — the
// page is the chrome (ADR-0001) — which also means it cannot be knocked out of place by a layout: it is
// `position: fixed`, above everything, and every window that shows a page shows the strip.
//
// One segment per tab, centred vertically, the active one brighter: the rail is deliberately weakened
// to an indicator. The browser process owns the tabs, so this asks (`/rail_state`) and answers
// (`/rail_activate`).
(() => {
  if (window.__skiff_rail) return

  // Geometry defaults from ADR-0006; `/rail_state` carries the config's overrides when they are set.
  const cfg = { width: 5, segment: 24, gap: 5, corner: 'round', fraction: 2 / 3 }

  let seq = 0
  const pending = new Map()
  // The channel answers every page through `__skiff_resolve`; ours is the one that knows about the
  // rail's own pending calls, and anything else is passed to whoever was there first (the console).
  const prior = window.__skiff_resolve
  window.__skiff_resolve = (id, answer) => {
    const settle = pending.get(id)
    if (settle) {
      pending.delete(id)
      settle(answer)
      return
    }
    if (typeof prior === 'function') prior(id, answer)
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
    'position:fixed;left:0;top:0;bottom:0;z-index:2147483646;display:flex;' +
    'flex-direction:column;align-items:center;justify-content:center;pointer-events:none'

  function paint(tabs) {
    const room = Math.max(0, window.innerHeight * cfg.fraction)
    const count = tabs.length
    let height = cfg.segment
    if (count > 0) {
      const needed = count * cfg.segment + (count - 1) * cfg.gap
      // When the room runs out the segments shrink together rather than overflow or scroll: a rail
      // that scrolls is no longer an indicator.
      if (needed > room) height = Math.max(3, (room - (count - 1) * cfg.gap) / count)
    }
    host.style.gap = cfg.gap + 'px'
    host.replaceChildren()
    for (const tab of tabs) {
      const seg = document.createElement('div')
      const radius = cfg.corner === 'square' ? '0' : Math.max(1, Math.round(cfg.width / 2)) + 'px'
      // The fill is the page's own colour, which on the page you are looking at is also its background —
      // so every segment carries a hairline ring. Without it the indicator on the active tab is
      // invisible exactly where it matters most.
      seg.style.cssText =
        `width:${cfg.width}px;height:${Math.round(height)}px;border-radius:${radius};` +
        `background:${tab.colour || '#8a919b'};opacity:${tab.active ? 1 : 0.55};` +
        'box-shadow:0 0 0 1px rgba(255,255,255,.38);pointer-events:auto;' +
        'transition:opacity 120ms ease'
      seg.title = tab.title || ''
      seg.addEventListener('mouseenter', () => {
        seg.style.opacity = tab.active ? 1 : 0.75
      })
      seg.addEventListener('mouseleave', () => {
        seg.style.opacity = tab.active ? 1 : 0.45
      })
      seg.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        ask({ verb: '/rail_activate', index: tab.index })
      })
      host.appendChild(seg)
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
