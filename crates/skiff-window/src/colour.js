// Skiff's theme-colour fallback for a live page (ADR-0006).
//
// The real palette comes from the page's thumbnail pixels (`collect.rs`: histogram, background
// removed, top colours by share). A live page in a native window has no pixels to read, so the page
// side only reports the one colour the page itself declares: `meta[name="theme-color"]`. No DOM
// scan, no computed-style walk — a page without a usable declaration stays colourless and the rail
// keeps its own grey until a thumbnail palette exists.
(() => {
  /** `#rgb`, `#rrggbb`, `rgb(...)`, `rgba(...)` as `[r, g, b]`; null if transparent/unreadable. */
  function parse(css) {
    const text = String(css || '').trim().toLowerCase()
    if (!text) return null
    const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/.exec(text)
    if (hex) {
      const h = hex[1]
      const one = (s) => parseInt(s.length === 1 ? s + s : s, 16)
      return [one(h.slice(0, 2)), one(h.slice(2, 4)), one(h.slice(4, 6))]
    }
    const rgb = /^rgba?\(([^)]+)\)$/.exec(text)
    if (rgb) {
      const parts = rgb[1].split(/[,\s/]+/).map((p) => parseFloat(p))
      const [r, g, b] = parts
      const a = parts.length > 3 ? parts[3] : 1
      if (![r, g, b].every(Number.isFinite) || !(a > 0.15)) return null
      return [clamp(r), clamp(g), clamp(b)]
    }
    return null
  }

  function clamp(n) {
    return Math.max(0, Math.min(255, Math.round(n)))
  }

  function chroma(c) {
    return Math.max(c[0], c[1], c[2]) - Math.min(c[0], c[1], c[2])
  }

  function distance(a, b) {
    return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2])
  }

  function toHex(c) {
    const h = (n) => clamp(n).toString(16).padStart(2, '0')
    return '#' + h(c[0]) + h(c[1]) + h(c[2])
  }

  function pageBackground() {
    const pick = (el) => {
      if (!el) return null
      return parse(getComputedStyle(el).backgroundColor)
    }
    return pick(document.body) || pick(document.documentElement) || [255, 255, 255]
  }

  function neutralFor(bg) {
    const lum = 0.2126 * bg[0] + 0.7152 * bg[1] + 0.0722 * bg[2]
    return lum > 140 ? '#3a3a3a' : '#c8c8c8'
  }

  function compute() {
    const bg = pageBackground()
    const meta = document.querySelector('meta[name="theme-color"]')
    const declared = parse(meta && meta.getAttribute('content'))
    // Many pages declare their background as the theme colour; a neutral or background-coloured
    // declaration is not a theme either. A page with only black/white/grey gets a contrasting
    // grey-black instead of nothing.
    if (declared && chroma(declared) >= 24 && distance(declared, bg) >= 48) {
      return toHex(declared)
    }
    return neutralFor(bg)
  }

  let last = null
  function send() {
    if (!window.__skiff_invoke) return
    const colour = compute()
    if (colour === last) return
    last = colour
    window.__skiff_invoke(0, JSON.stringify({ verb: '/page_color', colour }))
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', send, { once: true })
  } else {
    send()
  }
  document.addEventListener('visibilitychange', send)
})()
