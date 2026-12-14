// Skiff's scrollbar: the other half of the gutter (ADR-0006).
//
// The indicator and the scrollbar are one strip seen twice, so they share three numbers -- width, the
// inset from the window's edge, and the end shape -- and differ in one: the indicator's length is fixed
// because it counts tabs, the scrollbar's is proportional because it measures content, and it wears one
// colour because it carries no information beyond "there is more".
//
// Drawn in the page for the same reason the rail is: a native CEF window gives no paint hook, so a page
// is the only surface skiff can draw on. The platform's own scrollbar is hidden and this replaces it --
// a native one cannot be made 6px wide, cannot be inset, and its corners are not ours to shape.
(() => {
  if (window.__skiff_scroll) return

  const cfg = { width: 6, inset: 4, corner: 'round', colour: 'rgba(0,0,0,.32)' }

  // The native bar goes: `scrollbar-width` for the standard path, the pseudo-element for the engine
  // that still honours it. Both are needed; either alone leaves a bar on some page.
  function mount() {
    const style = document.createElement('style')
    // `display:none` on the pseudo-element is the one that actually takes the bar away in this engine;
    // `scrollbar-width` alone left a white native track sitting exactly where the thumb belongs.
    style.textContent =
    'html,body{scrollbar-width:none!important;-ms-overflow-style:none!important}' +
    'html::-webkit-scrollbar,body::-webkit-scrollbar{width:0!important;height:0!important;display:none!important}'
    document.documentElement.appendChild(style)

    const thumb = document.createElement('div')
    thumb.id = '__skiff_scroll'
    thumb.style.cssText =
    'position:fixed;right:0;top:0;pointer-events:auto;z-index:2147483645;' +
    'transition:opacity 160ms ease'
    document.documentElement.appendChild(thumb)

    let dragging = null // offset inside the thumb, in px, while the pointer holds it

    function radius() {
    return cfg.corner === 'square' ? '0' : Math.round(cfg.width / 2) + 'px'
  }

  function place() {
    const doc = document.documentElement
    const view = doc.clientHeight
    const total = Math.max(doc.scrollHeight, view)
    const visible = total > view + 1
    thumb.style.right = cfg.inset + 'px'
    thumb.style.width = cfg.width + 'px'
    thumb.style.borderRadius = radius()
    thumb.style.background = cfg.colour
    // Nothing to scroll: no bar. A thumb that fills the track and cannot move is noise.
    thumb.style.opacity = visible ? '1' : '0'
    thumb.style.pointerEvents = visible ? 'auto' : 'none'
    if (!visible) return
    const height = Math.max(24, Math.round((view * view) / total))
    const span = view - height
    const top = Math.round((doc.scrollTop / (total - view)) * span)
    thumb.style.height = height + 'px'
    thumb.style.top = top + 'px'
  }

  addEventListener('scroll', place, { passive: true })
  addEventListener('resize', place)

  thumb.addEventListener('mousedown', (event) => {
    event.preventDefault()
    event.stopPropagation()
    dragging = event.clientY - thumb.getBoundingClientRect().top
  })

  addEventListener('mousemove', (event) => {
    if (dragging === null) return
    const doc = document.documentElement
    const view = doc.clientHeight
    const total = Math.max(doc.scrollHeight, view)
    const height = thumb.getBoundingClientRect().height
    const span = view - height
    if (span <= 0) return
    const y = Math.min(Math.max(event.clientY - dragging, 0), span)
    doc.scrollTop = (y / span) * (total - view)
  })

  addEventListener('mouseup', () => {
    dragging = null
  })

  // The gutter's numbers come from the same config the rail reads (`strip { }`), so the two can never
  // drift into looking like different strips.
  const ask = window.__skiff_invoke
  if (typeof ask === 'function' && window.__skiff_on_answer) {
    window.__skiff_on_answer((id, answer) => {
      if (id !== 990001 || !answer || !answer.ok) return
      const geometry = answer.geometry || {}
      if (geometry.width) cfg.width = geometry.width
      if (typeof geometry.inset === 'number') cfg.inset = geometry.inset
      if (geometry.corner) cfg.corner = geometry.corner
      place()
    })
    ask(990001, JSON.stringify({ verb: '/rail_state' }))
  }

  window.__skiff_scroll = true
  place()
  // Images and fonts change the height after load, and there is no event for "the document grew".
  setInterval(place, 1000)
  }

  // Injected at context creation, when the document has no <html> yet: everything above waits.
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mount, { once: true })
  } else {
    mount()
  }
})()
