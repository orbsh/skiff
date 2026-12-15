// Skiff's scrollbar: the other half of the gutter (ADR-0006).
//
// One line. No track, no caps, no ring: at four pixels a rounded end is a rounding nobody can see, and a
// border around a line is only a thicker line. The indicator wears the bands, the ring and the optional
// round ends; the scrollbar carries no information beyond "there is more, and you are here", so it stays
// a line.
//
// It shares the gutter's width and inset with the indicator, because they are one strip seen twice.
//
// Drawn in the page for the same reason the rail is: a native CEF window gives no paint hook, so a page is
// the only surface skiff can draw on. And the platform's own bar cannot be four pixels wide, cannot be
// inset, and its corners are not ours to shape.
(() => {
  if (window.__skiff_scroll) return

  // `strip { width }` is logical pixels — CSS pixels, which is what a reader means by "four". Dividing by
  // devicePixelRatio would make the same setting mean a different thickness on a different monitor.
  const cfg = { width: 4, inset: 0, colour: 'rgba(0,0,0,.40)' }

  // The scroll keys' own numbers (`scroll { }` in the config). They live here because the arithmetic
  // does: one line is a line of *this* document's text, and a page is a share of a viewport only the
  // page can measure.
  const scroll = { stepLines: 1, overlapPercent: 20 }

  const px = (n) => n + 'px'

  // What scrolls: the document, in every page skiff can see into. (`mudra` also hunted a container in
  // the middle of the viewport for `chrome://` pages; skiff serves its own console, and a page whose
  // document does not scroll is a page with nothing to scroll.)
  const scroller = () => document.scrollingElement || document.documentElement

  // A line is one line of the page's own type, which is what `scrollStepLines 1` means.
  function lineHeight() {
    const size = parseFloat(getComputedStyle(document.documentElement).fontSize)
    return Number.isFinite(size) && size > 0 ? size : 16
  }

  // The bar's own placement, once there is a bar to place. A scroll key moves the page and the line
  // follows on its own `scroll` event a frame later; this only saves that frame, so a bar that is not
  // mounted yet costs nothing.
  let refreshBar = null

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
      case 'half':
        target.scrollTop += (n * view) / 2
        break
      case 'page': {
        const share = Math.max(0, Math.min(95, scroll.overlapPercent)) / 100
        target.scrollTop += n * view * (1 - share)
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
    const style = document.createElement('style')
    style.textContent =
      'html,body{scrollbar-width:none!important;-ms-overflow-style:none!important}' +
      'html::-webkit-scrollbar,body::-webkit-scrollbar{width:0!important;height:0!important;display:none!important}'
    document.documentElement.appendChild(style)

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
      line.style.background = cfg.colour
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
    if (typeof window.__skiff_invoke === 'function' && window.__skiff_on_answer) {
      window.__skiff_on_answer((id, answer) => {
        if (!answer || !answer.ok) return
        if (id === stateId) {
          const geometry = answer.geometry || {}
          if (geometry.width) cfg.width = geometry.width
          if (typeof geometry.inset === 'number') cfg.inset = geometry.inset
          place()
        }
        if (id === configId) {
          const keys = answer.config || {}
          if (Number.isFinite(Number(keys.scrollStepLines))) {
            scroll.stepLines = Math.max(1, Number(keys.scrollStepLines))
          }
          if (Number.isFinite(Number(keys.pageOverlapPercent))) {
            scroll.overlapPercent = Number(keys.pageOverlapPercent)
          }
        }
      })
      window.__skiff_invoke(stateId, JSON.stringify({ verb: '/rail_state' }))
      window.__skiff_invoke(configId, JSON.stringify({ verb: '/config' }))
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
