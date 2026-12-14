// Skiff's link hints.
//
// Run when the key is pressed, not injected on every load: a reader who never asks for hints should not
// pay for the script on every page. The native side appends one call — `__skiff_hint("here")` or
// `__skiff_hint("new")` — so this file only has to define the function.
//
// Two things are deliberate. The labels sit *on* the links (a picker strips the page of the very context
// that tells you which link you meant). And a hint session tells the browser process it is open, so the
// keys it uses may reach the page: `s`, `d` and `e` belong to skiff otherwise, and a label alphabet that
// avoids them would be a worse alphabet.
(() => {
  const ALPHABET = 'asdfghjkl;'
  let active = null

  /** Links a reader could plausibly mean: on screen, big enough to hit, not script hooks. */
  function candidates() {
    const out = []
    for (const el of document.querySelectorAll('a[href], area[href]')) {
      const href = el.href
      if (!href || href.startsWith('javascript:')) continue
      const r = el.getBoundingClientRect()
      if (r.width < 4 || r.height < 4) continue
      if (r.bottom < 0 || r.top > window.innerHeight) continue
      out.push({ el, href, rect: r })
    }
    return out
  }

  /** Fixed-width codes so no code is a prefix of another: `s`, `d`, then `sa`, `sd`, … */
  function codes(n) {
    let width = 1
    while (Math.pow(ALPHABET.length, width) < n) width++
    const out = []
    for (let i = 0; i < n; i++) {
      let text = ''
      let value = i
      for (let k = 0; k < width; k++) {
        text = ALPHABET[value % ALPHABET.length] + text
        value = Math.floor(value / ALPHABET.length)
      }
      out.push(text)
    }
    return out
  }

  /** Tell the browser process the session is over, whatever ended it. */
  function done() {
    if (active) {
      window.removeEventListener('keydown', active.onKey, true)
      active.root.remove()
      active = null
    }
    if (window.__skiff_invoke) {
      window.__skiff_invoke(0, JSON.stringify({ verb: '/session_done' }))
    }
  }

  function follow(item, mode) {
    // A page can neither make a tab nor a window; the browser process does both. `tab` is the main
    // window's strip, `window` is a swarm window of its own (ADR-0006).
    if (mode === 'tab' || mode === 'window' || mode === 'tile') {
      if (window.__skiff_invoke) {
        // `tile` is a pane beside this page, inside the same tab: the third destination (ADR-0006).
        const verb =
          mode === 'tab' ? '/tab_open' : mode === 'tile' ? '/tile_open' : '/window_open'
        window.__skiff_invoke(0, JSON.stringify({ verb, url: item.href }))
        return
      }
      window.open(item.href, '_blank')
      return
    }
    // In place, even for a link that would open a tab of its own: this mode's promise is that the page
    // you are reading is the page that changes.
    location.assign(item.href)
  }

  function start(mode) {
    done()
    const items = candidates()
    if (!items.length) return 'no links'
    const labels = codes(items.length)

    const root = document.createElement('div')
    root.id = '__skiff_hints'
    root.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647'
    const chip =
      'position:fixed;font:600 12px/1.15 ui-monospace,SFMono-Regular,monospace;' +
      'padding:1px 4px;border-radius:3px;background:#12161c;color:#9ad7ff;' +
      'box-shadow:0 0 0 1px #000a,0 1px 3px #0009'
    for (let i = 0; i < items.length; i++) {
      const r = items[i].rect
      const label = document.createElement('div')
      label.textContent = labels[i]
      label.style.cssText =
        chip + `left:${Math.max(0, r.left)}px;top:${Math.max(0, r.top)}px`
      root.appendChild(label)
    }
    document.documentElement.appendChild(root)

    let typed = ''
    const onKey = (event) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        done()
        return
      }
      const key = event.key.length === 1 ? event.key.toLowerCase() : ''
      if (!key || !ALPHABET.includes(key)) return
      // The page must not also act on a label key (`d` would scroll under the hints).
      event.preventDefault()
      event.stopPropagation()
      typed += key
      const hit = labels.findIndex((code) => code.startsWith(typed))
      if (hit < 0) {
        done()
        return
      }
      if (labels[hit] === typed) {
        const item = items[hit]
        done()
        follow(item, mode)
      }
    }
    window.addEventListener('keydown', onKey, true)
    active = { root, onKey }
    return 'ok'
  }

  window.__skiff_hint = start
})()
