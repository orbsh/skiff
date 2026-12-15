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

  // `strip { width }` is read as screen pixels, not CSS pixels: on a scaled display the two differ by
  // devicePixelRatio, and "four pixels" that renders as seven is not four pixels. Everything below is
  // authored in device pixels and divided once, here.
  const cfg = { width: 4, inset: 4, colour: 'rgba(0,0,0,.40)' }
  const dpr = () => window.devicePixelRatio || 1
  const px = (n) => n / dpr() + 'px'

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
    if (typeof window.__skiff_invoke === 'function' && window.__skiff_on_answer) {
      window.__skiff_on_answer((id, answer) => {
        if (id !== 990001 || !answer || !answer.ok) return
        const geometry = answer.geometry || {}
        if (geometry.width) cfg.width = geometry.width
        if (typeof geometry.inset === 'number') cfg.inset = geometry.inset
        place()
      })
      window.__skiff_invoke(990001, JSON.stringify({ verb: '/rail_state' }))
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
