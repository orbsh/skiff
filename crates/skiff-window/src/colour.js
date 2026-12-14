// Skiff's guess at a page's dominant colour, for the strip's segments (ADR-0006).
//
// The browser process cannot see pixels in a native window: CEF 158.0.7's public headers expose no
// screenshot and no bitmap, so the page is the only thing that can look at itself. This is the cheap
// path and it is a *hint*: `meta[name=theme-color]` when the page declares one, else the body's own
// background, else the background of the largest block that paints one. A page that says nothing gets
// no colour and the rail keeps its neutral grey.
(() => {
  /** `rgb()`/`rgba()` as hex, or '' for anything transparent or unreadable. */
  function hex(css) {
    const m = /^rgba?\(([^)]+)\)$/.exec((css || '').trim())
    if (!m) return ''
    const parts = m[1].split(',').map((p) => parseFloat(p))
    const [r, g, b] = parts
    const alpha = parts.length > 3 ? parts[3] : 1
    if (!(alpha > 0.15)) return ''
    const to = (n) => Math.round(n).toString(16).padStart(2, '0')
    return '#' + to(r) + to(g) + to(b)
  }

  /** The background of the biggest thing on screen that has one. */
  function largestPaint() {
    let best = ''
    let area = 0
    for (const el of document.querySelectorAll('body > *, main, header, section, article')) {
      const r = el.getBoundingClientRect()
      if (r.width * r.height < 40000) continue
      const own = hex(getComputedStyle(el).backgroundColor)
      if (!own) continue
      if (r.width * r.height > area) {
        area = r.width * r.height
        best = own
      }
    }
    return best
  }

  function compute() {
    const meta = document.querySelector('meta[name="theme-color"]')
    const declared = hex(meta && meta.content)
    if (declared) return declared
    const body = document.body && hex(getComputedStyle(document.body).backgroundColor)
    if (body) return body
    return largestPaint()
  }

  function send() {
    if (!window.__skiff_invoke) return
    const colour = compute()
    if (!colour) return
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
