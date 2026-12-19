// Skiff's scrollbar: the other half of the gutter (ADR-0006).
//
// One line. No track, no caps, no ring: at four pixels a rounded end is a rounding nobody can see, and a
// border around a line is only a thicker line. The indicator wears the bands, the ring and the optional
// round ends; the scrollbar carries no information beyond "there is more, and you are here", so it stays
// a line.
//
// Its own settings live under `scroll { scrollbarWidth scrollbarInset scrollbarColor }`, independent of
// the page indicator's `strip { width inset }`: the two lines sit on opposite edges and need not match.
//
// Drawn in the page for the same reason the rail is: a native CEF window gives no paint hook, so a page is
// the only surface skiff can draw on. And the platform's own bar cannot be four pixels wide, cannot be
// inset, and its corners are not ours to shape.
(() => {
  if (window.__skiff_scroll) return

  // `strip { width }` is logical pixels — CSS pixels, which is what a reader means by "four". Dividing by
  // devicePixelRatio would make the same setting mean a different thickness on a different monitor.
  // `scrollbarColor` picks between the translucent grey-black default and a tint derived from the
  // page's captured background (`page`).
  const cfg = { width: 4, inset: 0, colour: 'rgba(0,0,0,.40)', colourMode: 'grey' }

  // The scroll keys' own numbers (`scroll { }` in the config). They live here because the arithmetic
  // does: one line is a line of *this* document's text, and a page is a share of a viewport only the
  // page can measure.
  const scroll = {
    stepLines: 1,
    overlapPercent: 20,
    markColour: 'oklch(0.725 0.143 77.7)',
  }

  const px = (n) => n + 'px'

  // What scrolls: the document, or on the console the index's `main.tree` (the document itself is
  // fixed to the viewport there, so the ordinary scroll keys had nothing to move).
  const scroller = () => {
    const tree = location.protocol === 'skiff:' && location.host === 'panel' ? document.querySelector('main.tree') : null
    if (tree && tree.scrollHeight > tree.clientHeight + 1) return tree
    return document.scrollingElement || document.documentElement
  }

  // A line is one line of the page's own type, which is what `scrollStepLines 1` means.
  function lineHeight() {
    const size = parseFloat(getComputedStyle(document.documentElement).fontSize)
    return Number.isFinite(size) && size > 0 ? size : 16
  }

  // ---- the page-break marker ---------------------------------------------------------------
  // Paging keeps a share of the previous screen (`overlapPercent`), so the old screen's edge sits
  // inside the new one and nothing on screen says where. One transient band says it: a hard edge at
  // the old boundary, a gradient falling on the side the new content came from, so the line reads as
  // a comet tail and points the way the page moved. Ported from mudra's `markBoundary` with its ADR
  // (`docs/mudra/ADR-page-break-marker.md`): one line tall, alphas fixed, hue from `scroll markColor`.
  const MARK_HOLD_MS = 700
  const MARK_FADE_MS = 420
  const MARK_LINES = 1
  let markTimer = null

  // A CSS colour as [r, g, b]. Hex and rgb() by hand; everything else goes to a 1×1 canvas, because
  // `getComputedStyle` returns `oklch(…)` as it was written and the console's colour field writes
  // oklch — the syntax the marker must actually read.
  function parseColor(c) {
    const s = String(c || '').trim().toLowerCase()
    const hex = s.match(/^#([0-9a-f]{3,8})$/)
    if (hex) {
      let h = hex[1]
      if (h.length === 3 || h.length === 4) h = h.split('').map((x) => x + x).join('')
      if (h.length < 6) return null
      return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16))
    }
    const fn = s.match(/^rgba?\(([^)]+)\)$/)
    if (fn) {
      const parts = fn[1].split(/[,\s/]+/).filter(Boolean).map(parseFloat)
      if (parts.length < 3 || parts.slice(0, 3).some(Number.isNaN)) return null
      return parts.slice(0, 3)
    }
    if (!window.CSS || !CSS.supports('color', s)) return null
    const ctx = (parseColor.canvas ||= (() => {
      const c = document.createElement('canvas')
      c.width = 1
      c.height = 1
      return c.getContext('2d', { willReadFrequently: true })
    })())
    if (!ctx) return null
    ctx.clearRect(0, 0, 1, 1)
    ctx.fillStyle = '#000000'
    ctx.fillStyle = s
    ctx.fillRect(0, 0, 1, 1)
    const d = ctx.getImageData(0, 0, 1, 1).data
    return d[3] === 0 ? null : [d[0], d[1], d[2]]
  }

  // The boundary is measured, not assumed: `before` and the position after mean the marker still
  // lands right when the scroll was clamped at an end — and then it is off screen, so nothing is drawn.
  function markBoundary(dir, t, before) {
    const h = t.clientHeight || window.innerHeight
    const after = t.scrollTop
    if (Math.abs(after - before) < 4) return // nothing moved
    // the old view's bottom edge when we went down, its top edge when we went up
    const line = dir > 0 ? before + h - after : before - after
    if (line < 4 || line > h - 4) return
    // The document scroller's own rect sits at -scrollY; the viewport is the box there.
    const doc = t === (document.scrollingElement || document.documentElement)
    const box = doc
      ? { left: 0, top: 0, width: window.innerWidth, height: window.innerHeight }
      : t.getBoundingClientRect()
    const band = Math.min(lineHeight() * MARK_LINES, dir > 0 ? h - line : line)
    const top = dir > 0 ? line : line - band
    const [r, g, b] = parseColor(scroll.markColour) || [128, 128, 128]
    const hue = `${r},${g},${b}`
    const fade = dir > 0 ? 'to bottom' : 'to top'
    const grad = `linear-gradient(${fade}, rgba(${hue},.85) 0 1px, rgba(${hue},.3) 1px, rgba(${hue},0) 100%)`
    document.getElementById('__skiff_pagebreak')?.remove()
    clearTimeout(markTimer)
    const mark = document.createElement('div')
    mark.id = '__skiff_pagebreak'
    mark.style.cssText =
      `position:fixed;left:${box.left}px;top:${box.top + top}px;width:${box.width}px;` +
      `height:${band}px;background:${grad};opacity:1;` +
      `transition:opacity ${MARK_FADE_MS}ms ease-out;pointer-events:none;z-index:2147483000`
    document.documentElement.appendChild(mark)
    markTimer = setTimeout(() => {
      mark.style.opacity = '0'
      setTimeout(() => mark.remove(), MARK_FADE_MS + 60)
    }, MARK_HOLD_MS)
  }

  // The bar's own placement, once there is a bar to place. A scroll key moves the page and the line
  // follows on its own `scroll` event a frame later; this only saves that frame, so a bar that is not
  // mounted yet costs nothing.
  let refreshBar = null

  // Follow-page scrollbar colour: the palette sidecar's `background` is the area-largest single
  // colour the headless collector saw. A line in that colour would vanish into the page, so a light
  // background is darkened to 35% and a dark one is mixed 65% toward white, both translucent enough
  // to sit over content while keeping the page's hue.
  let pageId = 0
  let paletteId = 0
  let palettePending = false
  let paletteTries = 0
  let paletteTimer = 0
  let pageColour = ''

  function followColour(background) {
    const rgb = parseColor(background)
    if (!rgb) return ''
    const lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
    const out = rgb.map((v) => Math.round(lum > 140 ? v * 0.35 : v + (255 - v) * 0.65))
    return `rgba(${out[0]},${out[1]},${out[2]},.55)`
  }

  function barColour() {
    return cfg.colourMode === 'page' && pageColour ? pageColour : cfg.colour
  }

  /**
   * One scroll key, carried out. `what` is the move's name (the key table names moves, not pixels) and
   * `count` its direction and repetition: `page`, 1 is one screenful forward.
   *
   * A whole page keeps a share of the previous one (`scroll { overlapPercent }`, 20% by default), so
   * paging never replaces all the context at once — the same rule mudra had, for the same reason.
   */
  function scrollBy(what, count) {
    const target = scroller()
    const n = Number(count) || 1
    const view = target.clientHeight || window.innerHeight || 0
    switch (what) {
      case 'line':
        target.scrollTop += n * scroll.stepLines * lineHeight()
        break
      case 'column':
        target.scrollLeft += n * scroll.stepLines * lineHeight()
        break
      case 'half': {
        const before = target.scrollTop
        target.scrollTop += (n * view) / 2
        markBoundary(n < 0 ? -1 : 1, target, before)
        break
      }
      case 'page': {
        const share = Math.max(0, Math.min(95, scroll.overlapPercent)) / 100
        const before = target.scrollTop
        target.scrollTop += n * view * (1 - share)
        markBoundary(n < 0 ? -1 : 1, target, before)
        break
      }
      case 'top':
        target.scrollTop = 0
        break
      case 'bottom':
        target.scrollTop = target.scrollHeight
        break
      default:
        return
    }
    if (refreshBar) refreshBar()
  }

  window.__skiff_scroll_by = scrollBy

  function mount() {
    // The native bar goes. `display:none` on the pseudo-element is what actually removes it in this
    // engine; `scrollbar-width` alone left a white track sitting exactly where the line belongs.
    const scrollCss =
      'html,body{scrollbar-width:none!important;-ms-overflow-style:none!important}' +
      'html::-webkit-scrollbar,body::-webkit-scrollbar{width:0!important;height:0!important;display:none!important}'
    if (typeof window.__skiff_style === 'function') {
      window.__skiff_style('skiff-scroll-style', scrollCss)
    } else {
      const style = document.createElement('style')
      style.textContent = scrollCss
      document.documentElement.appendChild(style)
    }

    const line = document.createElement('div')
    line.id = '__skiff_scroll'
    line.style.cssText =
      'position:fixed;right:0;top:0;pointer-events:auto;z-index:2147483645;' +
      'transition:opacity 160ms ease'
    document.documentElement.appendChild(line)

    let dragging = null // offset inside the line, in px, while the pointer holds it

    function place() {
      const doc = document.documentElement
      const view = doc.clientHeight
      const total = Math.max(doc.scrollHeight, view)
      const visible = total > view + 1
      line.style.right = px(cfg.inset)
      line.style.width = px(cfg.width)
      line.style.background = barColour()
      // Nothing to scroll: no line. A thumb that fills the track and cannot move is noise.
      line.style.opacity = visible ? '1' : '0'
      line.style.pointerEvents = visible ? 'auto' : 'none'
      if (!visible) return
      const height = Math.max(24, Math.round((view * view) / total))
      const span = view - height
      const top = Math.round((doc.scrollTop / (total - view)) * span)
      line.style.height = height + 'px'
      line.style.top = top + 'px'
    }

    addEventListener('scroll', place, { passive: true })
    addEventListener('resize', place)
    refreshBar = place

    line.addEventListener('mousedown', (event) => {
      event.preventDefault()
      event.stopPropagation()
      dragging = event.clientY - line.getBoundingClientRect().top
    })

    addEventListener('mousemove', (event) => {
      if (dragging === null) return
      const doc = document.documentElement
      const view = doc.clientHeight
      const total = Math.max(doc.scrollHeight, view)
      const height = line.getBoundingClientRect().height
      const span = view - height
      if (span <= 0) return
      const y = Math.min(Math.max(event.clientY - dragging, 0), span)
      doc.scrollTop = (y / span) * (total - view)
    })

    addEventListener('mouseup', () => {
      dragging = null
    })

    // The gutter's numbers come from the same config the indicator reads (`strip { }`), so the two can
    // never drift into looking like different strips. `corner` is deliberately not consumed here.
    // The scroll keys' two numbers ride the same channel, from a verb of their own: the keys are read by
    // the browser process, which knows the move but not the page's line height, and the page knows the
    // geometry but must be told how far a key means.
    if (typeof window.__skiff_invoke === 'function' && window.__skiff_on_answer && typeof window.__skiff_id === 'function') {
      const stateId = window.__skiff_id()
      const configId = window.__skiff_id()
      const selfId = window.__skiff_id()

      function askPalette() {
        if (!pageId || palettePending) return
        palettePending = true
        paletteId = window.__skiff_id()
        window.__skiff_invoke(paletteId, JSON.stringify({ verb: '/page_palette', page_id: pageId }))
      }
      function retryPalette() {
        if (paletteTimer || paletteTries >= 3 || pageColour) return
        paletteTries += 1
        paletteTimer = setTimeout(() => {
          paletteTimer = 0
          if (cfg.colourMode === 'page' && pageId && !pageColour) askPalette()
        }, 1500 * paletteTries)
      }

      window.__skiff_on_answer((id, answer) => {
        if (!answer || !answer.ok) return
        if (id === stateId) {
          const geometry = answer.geometry || {}
          if (Number.isFinite(Number(geometry.scrollbarWidth))) {
            cfg.width = Math.max(1, Number(geometry.scrollbarWidth))
          }
          if (typeof geometry.scrollbarInset === 'number') cfg.inset = geometry.scrollbarInset
          if (geometry.scrollbarColor === 'page' || geometry.scrollbarColor === 'grey') {
            cfg.colourMode = geometry.scrollbarColor
          }
          place()
          if (cfg.colourMode === 'page' && pageId && !pageColour) askPalette()
          return
        }
        if (id === configId) {
          const keys = answer.config || {}
          if (Number.isFinite(Number(keys.scrollStepLines))) {
            scroll.stepLines = Math.max(1, Number(keys.scrollStepLines))
          }
          if (Number.isFinite(Number(keys.pageOverlapPercent))) {
            scroll.overlapPercent = Number(keys.pageOverlapPercent)
          }
          if (typeof keys.pageBreakColor === 'string' && keys.pageBreakColor.trim()) {
            scroll.markColour = keys.pageBreakColor
          }
          if (Number.isFinite(Number(keys.scrollbarWidth))) {
            cfg.width = Math.max(1, Number(keys.scrollbarWidth))
          }
          if (Number.isFinite(Number(keys.scrollbarInset))) {
            cfg.inset = Number(keys.scrollbarInset)
          }
          if (keys.scrollbarColor === 'page' || keys.scrollbarColor === 'grey') {
            cfg.colourMode = keys.scrollbarColor
          }
          place()
          if (cfg.colourMode === 'page' && pageId && !pageColour) askPalette()
          return
        }
        if (id === selfId) {
          const pid = Number(answer.page_id) || 0
          if (pid > 0) {
            pageId = pid
            askPalette()
          }
          return
        }
        if (paletteId && id === paletteId) {
          palettePending = false
          const background = typeof answer.background === 'string' ? answer.background.trim() : ''
          if (background) {
            const follow = followColour(background)
            if (follow) {
              pageColour = follow
              paletteTries = 0
              if (paletteTimer) {
                clearTimeout(paletteTimer)
                paletteTimer = 0
              }
            } else {
              retryPalette()
            }
          } else {
            retryPalette()
          }
          place()
        }
      })
      window.__skiff_invoke(stateId, JSON.stringify({ verb: '/rail_state' }))
      window.__skiff_invoke(configId, JSON.stringify({ verb: '/config' }))
      window.__skiff_invoke(selfId, JSON.stringify({ verb: '/page_self' }))
      // The gutter's numbers are settings, so they move while the browser runs. Nothing pushes, and a
      // scrollbar that read its width once would keep a width the config no longer says: this is the
      // call the browser process makes on every tab when the config changed.
      window.__skiff_scroll_poke = () => {
        window.__skiff_invoke(stateId, JSON.stringify({ verb: '/rail_state' }))
        window.__skiff_invoke(configId, JSON.stringify({ verb: '/config' }))
        if (cfg.colourMode === 'page' && pageId && !pageColour) askPalette()
        place()
      }
      const refreshPageColour = () => {
        if (cfg.colourMode === 'page' && pageId && !pageColour) {
          paletteTries = 0
          askPalette()
        }
      }
      addEventListener('focus', refreshPageColour)
      document.addEventListener('visibilitychange', () => {
        if (!document.hidden) refreshPageColour()
      })
    }

    window.__skiff_scroll = true
    place()
    // Images and fonts change the height after load, and there is no event for "the document grew".
    setInterval(place, 1000)
  }

  // Injected at context creation, when the document has no <html> yet: the DOM work waits.
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mount, { once: true })
  } else {
    mount()
  }
})()
