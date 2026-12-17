// Legacy, not injected: the console's surfaces are chosen through the rail's sub-chips and the `Alt+a`
// omnibar (`console `), so nothing loads this file any more. Kept only as the first overlay's source.
//
// The console's surfaces as a list (`Alt+q`), drawn over the console itself.
//
// The list is the console's own — `__skiff_sections`, which the console publishes (`crates/skiff-panel/ui/src/app.ts`)
// — and switching is the console's own `__skiff_set_view`, the call the rail's sub-chips already make. A
// second list kept in Rust would be a second list to keep in step, so there is not one.
//
// No chrome: a column of the rail's chips with their names beside them, because the page is the chrome
// (ADR-0001) and this is the rail's own vocabulary — the current surface at full weight, the cursor at
// full opacity, nothing else. Keyboard only, and it takes no pointer events at all.
(() => {
  if (window.__skiff_menu) return

  const FALLBACK = '#8a919b'
  const TEXT = '#e6eef7'

  // What the panel calls its surfaces, and whether it has published them yet: it does so when the
  // console mounts, which is after `load`, so a menu asked for early waits (see `show`).
  function sections() {
    const list = Array.isArray(window.__skiff_sections) ? window.__skiff_sections : []
    return list.filter((s) => s && typeof s.name === 'string' && s.name)
  }

  let open = null // { root, rows, list, at, onKey }

  function close() {
    if (!open) return false
    window.removeEventListener('keydown', open.onKey, true)
    open.root.remove()
    open = null
    return true
  }

  function mark() {
    for (const [index, row] of open.rows.entries()) row.style.opacity = index === open.at ? '1' : '0.45'
  }

  function pick() {
    const surface = open.list[open.at]
    close()
    if (typeof window.__skiff_set_view === 'function') window.__skiff_set_view(surface.name)
  }

  function onKey(event) {
    // Alt belongs to the panel: `Alt+1..7` switch a surface without this list, so an open menu gets out
    // of their way instead of swallowing them.
    if (event.altKey) return close()
    // Otherwise the menu is the keyboard's while it is up, the way a hint session is: nothing typed here
    // is meant for the page behind it.
    event.preventDefault()
    event.stopPropagation()
    if (event.key === 'Escape') return close()
    if (event.key === 'Enter') return pick()
    const back = event.key === 'ArrowUp' || (event.key === 'Tab' && event.shiftKey)
    const forward = event.key === 'ArrowDown' || (event.key === 'Tab' && !event.shiftKey)
    if (!back && !forward) return
    open.at = (open.at + (forward ? 1 : -1) + open.list.length) % open.list.length
    mark()
  }

  function draw(list) {
    // A menu asked for twice while the list was still coming is one menu, not two.
    close()
    const current = window.__skiff_view
    let at = list.findIndex((surface) => surface.name === current)
    if (at < 0) at = 0

    const root = document.createElement('div')
    root.id = '__skiff_menu'
    // Just right of the rail's column (the chip sits on the edge, so the menu clears it by a chip's width): the list reads as
    // what that column holds, and it takes no pointer events because it is not a thing to click.
    // Vertically centred, like the chips themselves.
    root.style.cssText =
      'position:fixed;left:4px;top:50%;transform:translateY(-50%);z-index:2147483647;' +
      'display:flex;flex-direction:column;gap:6px;pointer-events:none;' +
      `font:12px/1.1 ui-monospace,SFMono-Regular,monospace;color:${TEXT}`

    const rows = list.map((surface, index) => {
      const row = document.createElement('div')
      row.style.cssText = 'display:flex;align-items:center;gap:8px'
      // One chip per surface, the rail's own: same width, same colour, same rounded end.
      const chip = document.createElement('div')
      chip.style.cssText = `width:4px;height:14px;border-radius:1px;background:${surface.colour || FALLBACK}`
      const name = document.createElement('span')
      name.textContent = String(surface.name).toLowerCase()
      // No backing: a plate would be chrome, so the text carries its own shadow instead.
      name.style.textShadow = '0 0 4px rgba(0,0,0,.95)'
      if (surface.name === current) name.style.fontWeight = '700'
      const key = document.createElement('span')
      // The panel's own numbering, in this order (`Alt+1..7`, see `views` in lib.rs).
      key.textContent = `alt+${index + 1}`
      key.style.cssText = 'opacity:.55;text-shadow:0 0 4px rgba(0,0,0,.95)'
      row.append(chip, name, key)
      root.appendChild(row)
      return row
    })

    document.documentElement.appendChild(root)
    open = { root, rows, list, at, onKey }
    mark()
    window.addEventListener('keydown', onKey, true)
    return true
  }

  /** Open, or wait for the list to exist: the panel publishes it once it mounts, and a menu that opens
   * empty because it arrived 100 ms early is a menu the reader presses again. */
  function show(tries = 30) {
    const list = sections()
    if (list.length) return draw(list)
    if (tries <= 0) return false
    setTimeout(() => show(tries - 1), 100)
    return false
  }

  // The browser process pokes this (`Alt+q`); a second poke closes what the first opened.
  window.__skiff_menu = () => (open ? close() : show())
})()
