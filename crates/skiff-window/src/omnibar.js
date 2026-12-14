// skiff's omnibar: one input for "open", "new" and (later) commands.
//
// It is drawn by the page, not by a second CEF window: the window is already the place you are looking
// at, and a real overlay is the shortest path to a cursor in it. Installed with the page context beside
// `__skiff_hint` (see ipc.rs).
//
// Two things are deliberate. The page keeps its own keys while the bar is open — the browser process is
// told a session is running, so `s`, `d` and `e` reach the input instead of scrolling the page out from
// under it. And Enter is the only acceptance: an address field that acts on keystroke is a field you
// cannot fix a typo in.
(() => {
  const STYLE = `position:fixed;left:50%;top:12vh;transform:translateX(-50%);
    min-width:46vw;max-width:70vw;padding:10px 14px;border-radius:8px;
    background:#12161c;color:#e6eef7;font:15px/1.3 ui-monospace,SFMono-Regular,monospace;
    box-shadow:0 0 0 1px #2a3442,0 10px 40px #000a;z-index:2147483647;outline:none`

  let open = null

  /** Where the address goes. A host is not a search, and a search is not a host. */
  function target(text) {
    const value = text.trim()
    if (!value) return null
    if (/^[a-z][a-z0-9+.-]*:/i.test(value)) return value
    // A single token with a dot and no space is a host; anything else is a query.
    if (!/\s/.test(value) && /^[^\s/]+\.[^\s/]+/.test(value)) return `https://${value}`
    return `https://duckduckgo.com/?q=${encodeURIComponent(value)}`
  }

  function close() {
    if (!open) return
    open.root.remove()
    open = null
    if (window.__skiff_invoke) {
      window.__skiff_invoke(0, JSON.stringify({ verb: '/session_done' }))
    }
  }

  function submit(mode) {
    const field = open && open.field
    if (!field) return
    const url = target(field.value)
    close()
    if (!url) return
    if (mode === 'tab' || mode === 'window' || mode === 'tile') {
      if (window.__skiff_invoke) {
        const verb =
          mode === 'tab' ? '/tab_open' : mode === 'tile' ? '/tile_open' : '/window_open'
        window.__skiff_invoke(0, JSON.stringify({ verb, url }))
        return
      }
      window.open(url, '_blank')
      return
    }
    // In place, and not `window.open`: this mode's promise is that the page you are reading is what
    // changes.
    location.assign(url)
  }

  function start(mode) {
    close()
    const root = document.createElement('div')
    root.id = '__skiff_omnibar_root'
    root.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483646'
    const field = document.createElement('input')
    field.type = 'text'
    field.spellcheck = false
    field.autocomplete = 'off'
    field.placeholder =
      mode === 'tab'
        ? 'open in a new tab'
        : mode === 'window'
          ? 'open in a new window'
          : mode === 'tile'
            ? 'open beside this page'
            : 'open'
    field.style.cssText = STYLE + ';pointer-events:auto'
    root.appendChild(field)
    document.documentElement.appendChild(root)
    field.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        close()
        return
      }
      if (event.key === 'Enter') {
        event.preventDefault()
        event.stopPropagation()
        submit(mode)
        return
      }
      // The page must not see what is typed into the bar (vim keys would scroll behind it).
      event.stopPropagation()
    })
    open = { root, field }
    field.focus()
    return 'ok'
  }

  window.__skiff_omnibar = start
})()
