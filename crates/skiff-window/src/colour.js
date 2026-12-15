// Skiff's guess at a page's theme colour, for the strip's segments (ADR-0006).
//
// The browser process cannot see pixels in a native window: CEF 158.0.7's public headers expose no
// screenshot and no bitmap, so the page is the only thing that can look at itself. This is a *hint*,
// not truth: the page's declared `meta[name=theme-color]` when it is a usable colour, else the most
// prominent chromatic colour in the page's computed styles. The background (white, black, the page's
// own colour) is deliberately not returned: a chip painted in the page background is invisible on
// the page, and "most pixels" is always the background.
(() => {
  /** `#rgb`, `#rrggbb`, `rgb(...)`, `rgba(...)`, `color(srgb ...)` as `[r, g, b]`; null if transparent. */
  function parse(css) {
    const text = String(css || '').trim().toLowerCase()
    if (!text) return null
    const hex = /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/.exec(text)
    if (hex) {
      const h = hex[1]
      const one = (s) => parseInt(s.length === 1 ? s + s : s, 16)
      const a = h.length === 8 ? one(h.slice(6, 8)) / 255 : 1
      if (!(a > 0.15)) return null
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
    const srgb = /^color\(srgb\s+([^)]+)\)$/.exec(text)
    if (srgb) {
      const parts = srgb[1].split(/[\s/]+/).map((p) => parseFloat(p))
      const [r, g, b] = parts
      const a = parts.length > 3 ? parts[3] : 1
      if (![r, g, b].every(Number.isFinite) || !(a > 0.15)) return null
      return [Math.round(clamp(r * 255)), Math.round(clamp(g * 255)), Math.round(clamp(b * 255))]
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
      const st = getComputedStyle(el)
      return parse(st.backgroundColor)
    }
    return pick(document.body) || pick(document.documentElement) || [255, 255, 255]
  }

  function compute() {
    const bg = pageBackground()
    const meta = document.querySelector('meta[name="theme-color"]')
    const declared = parse(meta && meta.getAttribute('content'))
    // A declared colour is the page's own answer, but many pages declare the background as their
    // theme colour. A colour that is the background, or a plain white/black/grey, is not a theme.
    if (declared && chroma(declared) >= 24 && distance(declared, bg) >= 48) {
      return toHex(declared)
    }

    // Quantise to 5 bits per channel and score by visible area (backgrounds) or text length
    // (foregrounds). The score is a weight, not a pixel count: a large tinted panel is the theme,
    // a thick paragraph of black text is not.
    const buckets = new Map()
    function add(c, weight) {
      if (!c || weight <= 0) return
      const key = ((c[0] >> 3) << 10) | ((c[1] >> 3) << 5) | (c[2] >> 3)
      let bucket = buckets.get(key)
      if (!bucket) {
        bucket = { r: 0, g: 0, b: 0, w: 0 }
        buckets.set(key, bucket)
      }
      bucket.r += c[0] * weight
      bucket.g += c[1] * weight
      bucket.b += c[2] * weight
      bucket.w += weight
    }

    const skip = new Set([
      'SCRIPT',
      'STYLE',
      'NOSCRIPT',
      'META',
      'LINK',
      'TITLE',
      'HEAD',
      'BR',
      'WBR',
    ])
    const elements = document.querySelectorAll('body *')
    const limit = Math.min(elements.length, 4000)
    for (let i = 0; i < limit; i++) {
      const el = elements[i]
      if (skip.has(el.tagName)) continue
      const rect = el.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) continue
      const style = getComputedStyle(el)
      if (style.visibility === 'hidden' || style.display === 'none') continue
      if (parseFloat(style.opacity || '1') === 0) continue

      const fill = parse(style.backgroundColor)
      if (fill && distance(fill, bg) >= 48) {
        // Area, capped so one full-page gradient/wrapper cannot bury every smaller control.
        add(fill, Math.min(rect.width * rect.height, 400000))
      }

      let ownText = 0
      for (const node of el.childNodes) {
        if (node.nodeType === Node.TEXT_NODE) ownText += node.textContent.trim().length
      }
      if (ownText > 0) {
        const ink = parse(style.color)
        if (ink && distance(ink, bg) >= 48) {
          add(ink, Math.min(ownText, 80) * 300)
        }
      }
    }

    let best = null
    let bestWeight = 0
    for (const bucket of buckets.values()) {
      const c = [bucket.r / bucket.w, bucket.g / bucket.w, bucket.b / bucket.w]
      if (chroma(c) < 24 || distance(c, bg) < 48) continue
      if (bucket.w > bestWeight) {
        best = c
        bestWeight = bucket.w
      }
    }
    return best ? toHex(best) : ''
  }

  let last = ''
  function send() {
    if (!window.__skiff_invoke) return
    const colour = compute()
    if (!colour || colour === last) return
    last = colour
    window.__skiff_invoke(0, JSON.stringify({ verb: '/page_color', colour }))
  }

  // The context exists before the document does, so the first reading waits for it.
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', send, { once: true })
  } else {
    send()
  }
  // A page may pick its colour later (a theme switch, a lazy hero image).
  document.addEventListener('visibilitychange', send)
})()
