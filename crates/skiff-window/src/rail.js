// Skiff's strip, drawn as a rail (ADR-0006).
//
// Injected into every page like the hints, and for the same reason: CEF Views has no paint hook, so a
// page is the only surface skiff can draw on. The rail is therefore the page's own fixed overlay — the
// page is the chrome (ADR-0001) — which also means it cannot be knocked out of place by a layout: it is
// `position: fixed`, above everything, and every window that shows a page shows the strip.
//
// One **bar**, not one pill per tab: the bar's length is fixed and its interior is divided into bands,
// one per tab, each in its page's colour. More tabs means thinner bands, never a shorter bar — the
// indicator answers "how many, and which" at a glance, and a bar that shrinks answers neither. A tab
// that holds several tiled pages subdivides its band the same way.
//
// Hovering a band names it. A thumbnail belongs to the *window* (in tiled mode, hovering shows the
// whole window with the title of the tile under the cursor), so it is not drawn here.
(() => {
  if (window.__skiff_rail) return

  // Geometry defaults from ADR-0006; `/rail_state` carries the config's overrides when they are set.
  const cfg = { width: 5, length: 120, corner: 'round' }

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

  const bar = document.createElement('div')
  bar.style.cssText = 'display:flex;flex-direction:column;overflow:hidden;pointer-events:auto'
  host.appendChild(bar)

  function paint(tabs) {
    const radius = cfg.corner === 'square' ? '0' : Math.max(1, Math.round(cfg.width / 2)) + 'px'
    bar.style.width = cfg.width + 'px'
    // Fixed length: the bar is the same size with two tabs as with twenty.
    bar.style.height = cfg.length + 'px'
    bar.style.borderRadius = radius
    // A hairline ring, because a band is filled with the page's own colour and on the page you are
    // looking at that colour is also its background.
    bar.style.boxShadow = '0 0 0 1px rgba(255,255,255,.28)'
    bar.replaceChildren()
    for (const tab of tabs) {
      const band = document.createElement('div')
      // Every band takes the same share of the fixed bar: more tabs, thinner bands.
      // A hairline between bands: two pages whose colours are close (or a pale page next to a pale
      // one) would otherwise merge into a single bar, and a band nobody can see is not an indicator.
      const divider = tab === tabs[0] ? '' : 'box-shadow:inset 0 1px 0 rgba(0,0,0,.28);'
      band.style.cssText =
        `flex:1 1 0;min-height:0;background:${tab.colour || '#8a919b'};` +
        `opacity:${tab.active ? 1 : 0.6};transition:opacity 120ms ease;` +
        divider
      // The name, not a picture: a five-pixel band cannot show a page, and the tooltip is where
      // "which tab" is answered precisely.
      band.title = tab.title || ''
      band.addEventListener('mouseenter', () => {
        band.style.opacity = '1'
      })
      band.addEventListener('mouseleave', () => {
        band.style.opacity = tab.active ? '1' : '0.6'
      })
      band.addEventListener('mousedown', (event) => {
        event.preventDefault()
        event.stopPropagation()
        ask({ verb: '/rail_activate', index: tab.index })
      })
      bar.appendChild(band)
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
