// Skiff's omnibar: the address line and its candidate list, ported from mudra's command panel.
//
// Drawn by the page, not by a second CEF window: the window is already the place you are looking at,
// and an overlay is the shortest path to a caret in it. Installed with the page context beside
// `__skiff_hint` (ipc.rs), because a press must paint at once.
//
// The behaviour is mudra's, keystroke for keystroke. The first row IS the decision: Enter takes the
// highlighted one, and every keystroke puts the highlight back on it. The text you typed is a row of
// its own that says what Enter would do with it — open an address, search a phrase — and a row that
// starts with what you typed sits above it. Tab moves the highlight and never touches the line (a line
// that refilled itself would take the list away under the keystroke). Backspace on an empty line leaves
// the way Esc does, and the list never shows a row that belongs to a query that is not on the line.
(() => {
  if (window.__skiff_omnibar) return

  // One round trip per typing pause, not per keystroke: 60ms is under the gap between two keys pressed
  // at speed, so a word still collapses into one query.
  const DEBOUNCE_MS = 60
  // A query's answer is worth keeping: re-typing one you already ran (backspace, a second look) is then
  // instant instead of a list that blanks while the daemon is asked again.
  const ANSWER_CAP = 64

  const skin = {
    font: '12px monospace',
    height: 16,
    bg: 'oklch(0.956 0.055 96.2)',
    fg: 'oklch(0.344 0.007 48.5)',
    opacity: 0.62,
    blur: 12,
    scrollbar: 2,
  }

  // `browser { search }`: the template a phrase that is not an address is resolved through.
  let searchTemplate = 'https://www.google.com/search?q={q}'

  let open = null // { mode, root, field, list, items, sel, typed, timer, away, onKey }
  const answers = new Map() // query -> rows, most recent last

  // ---- the browser channel ----
  const waiting = new Map()
  if (window.__skiff_on_answer) {
    window.__skiff_on_answer((id, payload) => {
      const answer = waiting.get(id)
      if (!answer) return
      waiting.delete(id)
      answer(payload)
    })
  }

  /** One request, answered by the browser process; `null` when nothing answers in time. */
  function ask(verb, body, budget = 1500) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke) return resolve(null)
      // The page's one id source (ipc.rs's channel): the console and the rail hear this answer too.
      const id = window.__skiff_id()
      waiting.set(id, resolve)
      window.__skiff_invoke(id, JSON.stringify({ verb, ...body }))
      setTimeout(() => {
        if (waiting.delete(id)) resolve(null)
      }, budget)
    })
  }

  /** Fire and forget: the address a pick opens is not a request whose answer anyone reads. */
  function tell(verb, body) {
    if (window.__skiff_invoke) window.__skiff_invoke(0, JSON.stringify({ verb, ...body }))
  }

  // One read per page, at install: the panel's colours and the search template are needed the moment
  // the panel opens, and the opening must not wait for a round trip. The browser pokes this on a
  // config write, so the next open reads the new numbers.
  function applyConfig(answer) {
    const c = answer && answer.config
    if (!c) return
    if (typeof c.browserSearch === 'string' && c.browserSearch.includes('{q}')) {
      searchTemplate = c.browserSearch
    }
    if (typeof c.statusFont === 'string' && c.statusFont.trim()) skin.font = c.statusFont
    if (typeof c.statusHeight === 'number') skin.height = c.statusHeight
    if (typeof c.statusBlur === 'number') skin.blur = c.statusBlur
    if (typeof c.cmdOpacity === 'number') skin.opacity = c.cmdOpacity
    if (typeof c.cmdScrollbar === 'number') skin.scrollbar = c.cmdScrollbar
    if (typeof c.cmdBg === 'string' && c.cmdBg.trim()) skin.bg = c.cmdBg
    if (typeof c.cmdFg === 'string' && c.cmdFg.trim()) skin.fg = c.cmdFg
  }
  ask('/config').then(applyConfig)
  window.__skiff_omnibar_poke = () => {
    ask('/config').then(applyConfig)
  }

  // ---- what the typed line means ----
  // The rule is Chrome's, in the small: a scheme, or one token that names a host (a dot, `localhost`, an
  // IP, an explicit port). Everything else — any space, any bare word — searches.
  function looksLikeAddress(text) {
    const t = String(text || '').trim()
    if (!t || /\s/.test(t)) return false
    if (/^[a-z][a-z0-9+.-]*:/i.test(t)) return true
    const head = t.split(/[/?#]/)[0].toLowerCase()
    if (head === 'localhost') return true
    if (/^\d{1,3}(\.\d{1,3}){3}(:\d+)?$/.test(head)) return true
    if (head.includes(':')) return true
    return /^[^\s.]+(\.[^\s.]+)+$/.test(head)
  }

  function searchUrl(text) {
    const template = searchTemplate.includes('{q}') ? searchTemplate : searchTemplate + '{q}'
    return template.replace('{q}', encodeURIComponent(String(text || '').trim()))
  }

  /** The row for the literal text: the label is what you typed, the description says what Enter does. */
  function typedRow(text) {
    const t = String(text || '').trim()
    if (!t) return null
    // A host with no scheme is still an address; it is the scheme that is missing, not the host. Without
    // this the browser would resolve `one.test` against the page you are on.
    if (looksLikeAddress(t)) {
      const value = /^[a-z][a-z0-9+.-]*:/i.test(t) ? t : `https://${t}`
      return { label: t, desc: 'open', value, kind: 'literal' }
    }
    return { label: t, desc: 'search', value: searchUrl(t), kind: 'literal' }
  }

  /** The address as a person would type it — no scheme, no `www.` — so `xinminghui` matches the row. */
  const bare = (url) =>
    String(url || '')
      .replace(/^[a-z][a-z0-9+.-]*:\/\//i, '')
      .replace(/^www\./i, '')

  // Order: the row that starts with what you typed (if any), then the typed text itself, then
  // everything else in the order the daemon ranked it.
  function addressRows(typed, rows) {
    const q = typed ? typed.label.trim().toLowerCase() : ''
    const lead = q ? rows.find((r) => String(r.bare || '').toLowerCase().startsWith(q)) : null
    const rest = lead ? rows.filter((r) => r !== lead) : rows
    return [...(lead ? [lead] : []), ...(typed ? [typed] : []), ...rest]
  }

  // ---- the answer memory ----
  function remember(query, rows) {
    answers.delete(query)
    answers.set(query, rows)
    if (answers.size > ANSWER_CAP) answers.delete(answers.keys().next().value)
  }

  /** The rows for the longest prefix of this query already answered, or the last full list. */
  function nearest(query) {
    for (let i = query.length; i > 0; i--) {
      const hit = answers.get(query.slice(0, i))
      if (hit) return hit
    }
    return answers.get('') || null
  }

  // ---- the panel ----

  /** A colour token at an alpha: `oklch(…)` takes ` / a`, hex and `rgb()` become `rgba()`. */
  function tint(css, alpha) {
    const text = String(css || '').trim()
    if (!(alpha < 1)) return text
    const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(text)
    if (hex) {
      const h = hex[1].length === 3 ? hex[1].split('').map((c) => c + c).join('') : hex[1]
      const n = parseInt(h, 16)
      return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${alpha})`
    }
    const call = /^(oklch|oklab|hsl|hsla|lab|lch|color)\(([^)]*)\)$/i.exec(text)
    if (call && !call[2].includes('/')) return `${call[1]}(${call[2]} / ${alpha})`
    return text
  }

  function render() {
    const { list, items } = open
    open.sel = Math.min(open.sel, Math.max(0, items.length - 1))
    list.textContent = ''
    // Two columns when any row carries a description: the name pads to the widest one (monospace), so
    // a url never blurs into its title.
    const width = items.some((it) => it.desc) ? Math.max(...items.map((it) => (it.label || '').length)) : 0
    items.forEach((item, i) => {
      const row = document.createElement('div')
      const name = document.createElement('span')
      const pad = width ? ' '.repeat(2 + Math.max(0, width - (item.label || '').length)) : ' '
      name.textContent = (i === open.sel ? '» ' : '  ') + (item.label || '') + pad
      row.appendChild(name)
      if (width) {
        const desc = document.createElement('span')
        desc.textContent = item.desc || ''
        desc.style.opacity = '.55'
        row.appendChild(desc)
      }
      row.style.cssText =
        `font:${skin.font};height:${skin.height + 2}px;line-height:${skin.height + 2}px;padding:0 6px;` +
        'white-space:pre;box-sizing:border-box;' +
        `background:${i === open.sel ? 'oklch(0 0 0 / 0.18)' : 'transparent'}`
      list.appendChild(row)
    })
  }

  /** Ask for the rows this line means. The keystroke paints from the cache; the answer replaces it. */
  function filter(text) {
    if (!open) return
    open.typed = text
    open.sel = 0
    clearTimeout(open.timer)
    const typed = typedRow(text)
    const query = text.trim().toLowerCase()
    // Rows for a longer query must never stand in under this one: that is a row Enter would take you
    // to by mistake. A prefix's rows are the honest stand-in, and the typed row is always first.
    const cached = nearest(query)
    open.items = addressRows(typed, cached || [])
    render()

    const fire = async () => {
      const answer = await ask('/ctx_pages', { q: text.trim() })
      if (!open || open.typed !== text) return // a newer keystroke already asked
      if (!answer || answer.ok === false) {
        // A dead round trip keeps what is on screen — a stale list beats one that empties itself while
        // you type — and says why only when the typed row is all there is.
        if (cached) return
        open.items = [...addressRows(typed, []), { label: `! ${(answer && answer.err) || 'no answer'}`, kind: 'error' }]
        return render()
      }
      const rows = (answer.pages || []).map((p) => ({
        label: p.url,
        desc: p.title || '',
        value: p.url,
        kind: 'url',
        bare: bare(p.url),
      }))
      remember(query, rows)
      open.items = addressRows(typed, rows)
      render()
    }
    // The panel's first state (an empty line) has no next keystroke coming: ask now.
    if (!text.trim()) fire()
    else open.timer = setTimeout(fire, DEBOUNCE_MS)
  }

  /** Where the pick goes. `here` is this page; the browser process owns the other two destinations. */
  function go(url, mode) {
    if (mode === 'tab' || mode === 'window' || mode === 'tile') {
      const verb = mode === 'tab' ? '/tab_open' : mode === 'tile' ? '/tile_open' : '/window_open'
      return tell(verb, { url })
    }
    location.assign(url)
  }

  function pick(candidate) {
    // The session is over the moment Enter is pressed, whether it opens something or not: the browser
    // process holds the page's keys until it hears that, and a pick is not Esc's only neighbour here.
    const mode = open.mode
    const line = open.field.value
    // An error row is a diagnosis, not a target; anything else that is not a url row still means the
    // text on the line.
    const chosen =
      candidate && (candidate.kind === 'url' || candidate.kind === 'literal') ? candidate.value : ''
    const url = chosen || (typedRow(line) || {}).value || ''
    end()
    // An empty line has nothing to open and Esc is the way out of one: Enter is not a second Esc.
    if (url) go(url, mode)
  }

  function teardown() {
    if (!open) return
    document.removeEventListener('mousedown', open.away, true)
    document.removeEventListener('keydown', open.onKey, true)
    clearTimeout(open.timer)
    open.root.remove()
    document.getElementById('__skiff_omnibar_scroll')?.remove()
    open = null
  }

  /** Every way out except a pick: the session is over, and the browser process has to hear it or it
   * would keep the page's keys to itself for the life of the page. */
  function end() {
    const was = !!open
    teardown()
    if (was) tell('/session_done', {})
  }

  function start(mode) {
    teardown()
    const frost =
      skin.blur > 0
        ? `-webkit-backdrop-filter:blur(${skin.blur}px);backdrop-filter:blur(${skin.blur}px);`
        : ''
    // Placed and sized by ratios, not pixels: a third of the way down, a third of the viewport tall, half
    // of it wide, so the list ends before the middle of what you were reading.
    const root = document.createElement('div')
    root.id = '__skiff_omnibar'
    root.style.cssText =
      'position:fixed;left:50%;transform:translateX(-50%);top:calc(100vh / 3);' +
      'max-height:calc(100vh / 3);width:50vw;z-index:2147483647;' +
      'display:flex;flex-direction:column;box-sizing:border-box;overflow:hidden;' +
      `background:${tint(skin.bg, skin.opacity)};color:${skin.fg};${frost}` +
      'border-radius:6px;box-shadow:0 6px 24px rgba(0,0,0,.22)'

    const field = document.createElement('input')
    field.id = '__skiff_omnibar_field'
    field.type = 'text'
    field.spellcheck = false
    field.autocomplete = 'off'
    // The destination is the one thing this panel cannot say elsewhere: skiff has no status bar, and
    // `o`, `O` and `Alt+o` differ only in where the page lands.
    field.placeholder =
      mode === 'tab' ? 'open in a new tab' : mode === 'window' ? 'open in a new window' : 'open here'
    field.style.cssText =
      `height:${skin.height}px;flex:0 0 auto;width:100%;box-sizing:border-box;padding:0 8px;` +
      `margin:0;border:0;outline:0;background:transparent;color:inherit;font:${skin.font}`

    const box = document.createElement('div')
    box.id = '__skiff_omnibar_box'
    box.style.cssText = 'flex:1 1 auto;min-height:0;overflow-y:auto'
    const list = document.createElement('div')
    box.appendChild(list)

    // The list's scrollbar: a thumb and nothing else — no track, no frame, no radius. Pseudo-element
    // rules cannot ride in an inline style, so the panel carries one scoped <style>.
    document.getElementById('__skiff_omnibar_scroll')?.remove()
    const sheet = document.createElement('style')
    sheet.id = '__skiff_omnibar_scroll'
    sheet.textContent =
      `#__skiff_omnibar_box::-webkit-scrollbar{width:${skin.scrollbar}px;height:${skin.scrollbar}px;background:transparent}` +
      '#__skiff_omnibar_box::-webkit-scrollbar-track{background:transparent;border:none}' +
      `#__skiff_omnibar_box::-webkit-scrollbar-thumb{background:${tint(skin.fg, 0.45)};border:none;border-radius:0}` +
      '#__skiff_omnibar_box::-webkit-scrollbar-corner{background:transparent}'
    document.documentElement.appendChild(sheet)

    root.appendChild(field)
    root.appendChild(box)
    document.documentElement.appendChild(root)

    const away = (event) => {
      // A click on the page moves the caret out of a panel that is still on screen: left open, it would
      // hold the page's keys while nobody is typing into it.
      if (open && !open.root.contains(event.target)) end()
    }
    // Esc is the one key that must work from anywhere: a panel that lost its caret is still a panel.
    const onKey = (event) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      event.stopPropagation()
      end()
    }

    open = { mode, root, field, list, items: [], sel: 0, typed: '', timer: 0, away, onKey }
    document.addEventListener('mousedown', away, true)
    document.addEventListener('keydown', onKey, true)

    field.addEventListener('input', () => filter(field.value))
    field.addEventListener('keydown', (event) => {
      if (!open) return
      // Nothing typed into the bar is the page's: `d` and `e` are scroll keys out there.
      event.stopPropagation()
      if (event.key === 'Enter') {
        event.preventDefault()
        return pick(open.items[open.sel] || null)
      }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault()
        const step = event.key === 'ArrowDown' ? 1 : -1
        open.sel = Math.max(0, Math.min(open.items.length - 1, open.sel + step))
        return render()
      }
      if (event.key === 'Tab') {
        event.preventDefault()
        if (!open.items.length) return
        // One row: there is nothing to cycle to, so Tab does the other half of its job and completes the
        // line with it — otherwise the key reads as dead.
        if (open.items.length === 1) {
          open.field.value = open.items[0].value || ''
          return filter(open.field.value)
        }
        const step = event.shiftKey ? -1 : 1
        open.sel = (open.sel + step + open.items.length) % open.items.length
        return render()
      }
      // An empty line has nothing left to delete: the key leaves, which is what a reader means by it.
      if (event.key === 'Backspace' && field.value === '') {
        event.preventDefault()
        return end()
      }
    })

    filter('')
    field.focus()
    return 'ok'
  }

  window.__skiff_omnibar = start
})()
