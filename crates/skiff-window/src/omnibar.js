// Skiff's omnibar: one command line for addresses, console surfaces and user commands. The
// command registry and completion engine live in `commandline.js`; this file is the panel that draws
// their rows and starts them prefilled (`open `, `new `, `console `) or blank (`:`).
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
  const commands = window.__skiff_commands
  if (!commands) return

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

  let open = null // { mode, destination, root, field, list, items, sel, typed, timer, away, onKey }
  const answers = new Map() // query -> rows, most recent last
  let customNames = [] // config-defined commands, replaced on a config change
  let filterSeq = 0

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
    if (c.commands && typeof c.commands === 'object') defineCustomCommands(c.commands)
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

  function looksLikePath(text) {
    const t = String(text || '').trim()
    if (!t || /\s/.test(t)) return false
    return t.startsWith('/') || t === '~' || t.startsWith('~/') || t.startsWith('./') || t.startsWith('../')
  }

  function searchUrl(text) {
    const template = searchTemplate.includes('{q}') ? searchTemplate : searchTemplate + '{q}'
    return template.replace('{q}', encodeURIComponent(String(text || '').trim()))
  }

  /** The row for the literal text: the label is what you typed, the description says what Enter does. */
  function typedRow(text) {
    const t = String(text || '').trim()
    if (!t) return null
    if (looksLikePath(t)) {
      return { label: t, desc: 'open file', value: t, kind: 'literal' }
    }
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

  /** The window-instance marker: a hollow square for main (`0`), four corners with the number inside
   * for sidecar N (`1`..`9`). Laid out in a 2ch slot so the monospace columns stay aligned. */
  const SVG_NS = 'http://www.w3.org/2000/svg'
  function instanceMarker(instance) {
    const slot = document.createElement('span')
    slot.style.cssText = 'display:inline-block;width:2ch;vertical-align:-1px'
    const svg = document.createElementNS(SVG_NS, 'svg')
    svg.setAttribute('viewBox', '0 0 24 24')
    svg.setAttribute('aria-hidden', 'true')
    svg.setAttribute('fill', 'none')
    svg.setAttribute('stroke', 'currentColor')
    svg.style.cssText = 'width:10px;height:10px;display:inline-block;vertical-align:middle'
    const path = document.createElementNS(SVG_NS, 'path')
    if (instance > 0) {
      svg.setAttribute('stroke-width', '1.4')
      svg.setAttribute('stroke-linecap', 'square')
      path.setAttribute('d', 'M5.5 9.5V5.5h4M14.5 5.5h4v4M18.5 14.5v4h-4M9.5 18.5h-4v-4')
      svg.appendChild(path)
      const text = document.createElementNS(SVG_NS, 'text')
      text.setAttribute('x', '12')
      text.setAttribute('y', '15.2')
      text.setAttribute('text-anchor', 'middle')
      text.setAttribute('font-size', '9')
      text.setAttribute('fill', 'currentColor')
      text.setAttribute('stroke', 'none')
      text.textContent = String(instance)
      svg.appendChild(text)
    } else {
      svg.setAttribute('stroke-width', '1.2')
      svg.setAttribute('stroke-linejoin', 'round')
      path.setAttribute('d', 'M5.5 5.5h13v13h-13z')
      svg.appendChild(path)
    }
    slot.appendChild(svg)
    return slot
  }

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
    const { list } = open
    const items = Array.isArray(open.items) ? open.items.filter((it) => it && typeof it === 'object') : []
    open.items = items
    open.sel = Math.min(open.sel, Math.max(0, items.length - 1))
    list.textContent = ''
    // Two columns when any row carries a description: the name pads to the widest one (monospace), so
    // a url never blurs into its title.
    const markerLen = (it) => (it.mark != null ? 2 : 0)
    const width = items.some((it) => it.desc) ? Math.max(...items.map((it) => (it.label || '').length + markerLen(it))) : 0
    items.forEach((item, i) => {
      const row = document.createElement('div')
      const name = document.createElement('span')
      const pad = width ? ' '.repeat(2 + Math.max(0, width - (item.label || '').length - markerLen(item))) : ' '
      name.textContent = i === open.sel ? '» ' : '  '
      if (item.mark != null) name.appendChild(instanceMarker(Number(item.mark) || 0))
      name.appendChild(document.createTextNode((item.label || '') + pad))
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

  // ---- the built-in commands ----
  // `open` and `new` are the same address completer under two destinations; `console` lists the
  // console's surfaces in the order the console published them (fixed, never ranked).

  function addressPlaceholder(which, ctx) {
    const sidecar = ctx && (ctx.destination === 'sidecar' || ctx.destination === 'window')
    if (which === 'new') {
      return sidecar ? 'address or search (new sidecar)' : 'address or search (new tab)'
    }
    if (sidecar) return 'address or search (new sidecar)'
    if (ctx && ctx.destination === 'tab') return 'address or search (new tab)'
    return 'address or search (here)'
  }

  function addressPreview(arg) {
    const query = String(arg || '').trim().toLowerCase()
    return addressRows(typedRow(arg), nearest(query) || [])
  }

  async function addressComplete(arg) {
    const query = String(arg || '').trim().toLowerCase()
    const cached = nearest(query)
    const answer = await ask('/ctx_pages', { q: String(arg || '').trim() })
    const typed = typedRow(arg)
    if (!answer || answer.ok === false) {
      if (cached) return addressRows(typed, cached)
      return [
        ...addressRows(typed, []),
        { label: `! ${(answer && answer.err) || 'no answer'}`, kind: 'error' },
      ]
    }
    const rows = (answer.pages || []).map((p) => ({
      label: p.url,
      desc: p.title || '',
      value: p.url,
      kind: 'url',
      bare: bare(p.url),
    }))
    remember(query, rows)
    return addressRows(typed, rows)
  }

  function openAddress(arg, item, destination) {
    const chosen =
      item && (item.kind === 'url' || item.kind === 'literal') ? item.value : ''
    const url = chosen || (typedRow(arg) || {}).value || ''
    if (url) go(url, destination)
  }

  commands.define({
    name: 'open',
    desc: 'open an address or search here',
    placeholder: (_arg, ctx) => addressPlaceholder('open', ctx),
    preview: (arg) => addressPreview(arg),
    complete: (arg) => addressComplete(arg),
    delay: DEBOUNCE_MS,
    run: (arg, item, ctx) => {
      const destination = ctx && ctx.destination ? ctx.destination : 'here'
      openAddress(arg, item, destination === 'window' ? 'sidecar' : destination)
    },
  })

  commands.define({
    name: 'new',
    desc: 'open an address or search in a new tab',
    placeholder: (_arg, ctx) => addressPlaceholder('new', ctx),
    preview: (arg) => addressPreview(arg),
    complete: (arg) => addressComplete(arg),
    delay: DEBOUNCE_MS,
    run: (arg, item, ctx) => {
      const destination =
        ctx && (ctx.destination === 'window' || ctx.destination === 'sidecar') ? 'sidecar' : 'tab'
      openAddress(arg, item, destination)
    },
  })

  function readRows(arg) {
    const t = String(arg || '').trim()
    if (!t) return []
    const raw = /^--raw(?:\s+|$)/.test(t)
    const body = raw ? t.replace(/^--raw\s*/, '') : t
    if (!body) return []
    const isUrl = /^[a-z][a-z0-9+.-]*:/i.test(body)
    return [
      {
        label: `read ${t}`,
        desc: raw ? 'open in browser PDF viewer' : isUrl ? 'open url' : 'open local file',
        value: t,
        kind: 'literal',
      },
    ]
  }

  commands.define({
    name: 'read',
    desc: 'read a document file or url',
    placeholder: () => 'path or url (--raw for the browser PDF viewer)',
    preview: (arg) => readRows(arg),
    complete: async (arg) => readRows(arg),
    delay: 0,
    run: (arg, item) => {
      const value = item && item.value ? item.value : String(arg || '').trim()
      const raw = /^--raw(?:\s+|$)/.test(value)
      const target = raw ? value.replace(/^--raw\s*/, '').trim() : value
      if (target) go(target, 'here', true, raw)
    },
  })

  function feedRows(arg) {
    const t = String(arg || '').trim()
    if (!t || /\s/.test(t)) return []
    return [{ label: `feed ${t}`, desc: 'subscribe to this RSS/Atom feed', value: t, kind: 'literal' }]
  }

  commands.define({
    name: 'feed',
    desc: 'subscribe to an RSS/Atom feed',
    placeholder: () => 'http(s) feed url',
    preview: (arg) => feedRows(arg),
    complete: async (arg) => feedRows(arg),
    delay: 0,
    run: (arg, item) => {
      const value = item && item.value ? item.value : String(arg || '').trim()
      if (!/^https?:\/\//i.test(value)) {
        if (window.__skiff_message) window.__skiff_message('feed needs an http(s) url')
        return
      }
      if (window.__skiff_message) window.__skiff_message('fetching feed…')
      ask('/feed_add', { url: value }, 25000).then((answer) => {
        if (!window.__skiff_message) return
        if (answer && answer.ok) {
          window.__skiff_message(`feed: ${answer.title || value} — ${answer.entries ?? 0} entries${answer.new ? ` (${answer.new} new)` : ''}`)
        } else {
          window.__skiff_message('feed failed: ' + ((answer && answer.err) || 'no answer'))
        }
      })
    },
  })

  // Console surfaces, in the console's own order, cached between opens. A click (or a pick) asks
  // the browser process to show the console tab and switch its view — works from any page.
  let consoleCache = null

  function consoleRows(arg) {
    if (!consoleCache) return null
    const q = String(arg || '').trim().toLowerCase()
    return consoleCache.sections
      .filter((s) => s && typeof s.name === 'string')
      .filter((s) => !q || String(s.name).toLowerCase().includes(q))
      .map((s) => {
        const name = String(s.name).toLowerCase()
        return {
          label: name,
          desc: name === consoleCache.view ? 'current' : 'console surface',
          value: String(s.name),
          kind: 'console',
        }
      })
  }

  commands.define({
    name: 'q',
    desc: 'close this page',
    takesArg: false,
    placeholder: () => '',
    preview: () => [],
    complete: async () => [],
    delay: 0,
    run: () => tell('/close_self', {}),
  })

  commands.define({
    name: 'console',
    desc: 'switch the console surface',
    placeholder: () => 'console surface (fixed order)',
    preview: (arg) => consoleRows(arg),
    complete: async (arg) => {
      const answer = await ask('/console_sections')
      if (!answer || answer.ok === false) {
        if (consoleCache) return consoleRows(arg) || []
        return [{ label: `! ${(answer && answer.err) || 'console unavailable'}`, kind: 'error' }]
      }
      consoleCache = {
        sections: Array.isArray(answer.sections) ? answer.sections : [],
        view: String(answer.view || ''),
      }
      return consoleRows(arg) || []
    },
    run: (arg, item) => {
      const view =
        item && item.kind === 'console' ? item.value : String(arg || '').trim().toLowerCase()
      if (view) tell('/console_view', { view })
    },
  })

  // Open pages across every window, most recently viewed first (MRU), as `/active_pages` returns
  // them. The marker on each row is the window instance: square for main, numbered corners for
  // sidecar N (same as the index's marker).
  let activePagesCache = null

  function activePagesRows(arg) {
    if (!activePagesCache) return null
    const q = String(arg || '').trim().toLowerCase()
    return activePagesCache
      .filter((p) => !q || `${p.title || ''} ${p.url || ''}`.toLowerCase().includes(q))
      .map((p) => ({
        label: p.title || p.url || `page ${p.page_id}`,
        desc: p.url || '',
        value: String(p.page_id),
        page_id: p.page_id,
        kind: 'page',
        mark: Number.isFinite(Number(p.instance)) ? Number(p.instance) : 0,
      }))
  }

  commands.define({
    name: 'pages',
    desc: 'switch to an open page',
    placeholder: () => 'open pages across windows',
    preview: (arg) => activePagesRows(arg),
    complete: async (arg) => {
      const [answer, stored] = await Promise.all([
        ask('/active_pages'),
        // Stored rows only enrich titles/urls; a slow or dead daemon must not hold the list (or
        // the browser) hostage just to fill a title that the live tab already carries.
        ask('/ctx_pages', {}, 400),
      ])
      if (!answer || answer.ok === false) {
        if (activePagesCache) return activePagesRows(arg) || []
        return [{ label: `! ${(answer && answer.err) || 'no answer'}`, kind: 'error' }]
      }
      const details = new Map()
      for (const row of stored && Array.isArray(stored.pages) ? stored.pages : []) {
        if (row && typeof row === 'object') details.set(Number(row.id), row)
      }
      activePagesCache = (Array.isArray(answer.pages) ? answer.pages : [])
        .filter((p) => p && typeof p === 'object')
        .map((p) => {
        const row = details.get(Number(p.page_id))
        return {
          ...p,
          title: (row && row.title) || p.title || '',
          url: (row && row.url) || p.url || '',
        }
      })
      const rows = activePagesRows(arg) || []
      if (!rows.length) {
        const q = String(arg || '').trim()
        return [
          {
            label: q ? `! no open page matches "${q}"` : '! no open pages',
            desc: '',
            value: '',
            kind: 'error',
          },
        ]
      }
      return rows
    },
    delay: 30,
    run: (_arg, item) => {
      const id = item && item.kind === 'page' ? Number(item.page_id) : 0
      if (id) tell('/focus_page', { page_id: id })
    },
  })

  // User commands from `commands { name { url "…"; desc "…"; placeholder "…"; destination "tab" } }`.
  // They ride the same registry: a URL template is the whole command for now; `{q}` takes the
  // argument (URL-encoded), and without `{q}` the URL is opened as it stands.
  function defineCustomCommands(defs) {
    for (const name of customNames) commands.undefine(name)
    customNames = []
    const builtin = new Set(['open', 'new', 'read', 'console', 'q', 'pages'])
    for (const [rawName, def] of Object.entries(defs || {})) {
      if (!def || typeof def !== 'object') continue
      const name = String(rawName || '').trim()
      if (!name || builtin.has(name)) continue
      const template = typeof def.url === 'string' ? def.url : ''
      if (!template) continue
      const desc = typeof def.desc === 'string' ? def.desc : name
      const placeholder = typeof def.placeholder === 'string' ? def.placeholder : desc
      const destination =
        def.destination === 'tab'
          ? 'tab'
          : def.destination === 'sidecar' || def.destination === 'window'
            ? 'sidecar'
            : 'here'
      const resolve = (arg) =>
        template.includes('{q}')
          ? template.replaceAll('{q}', encodeURIComponent(String(arg || '').trim()))
          : template
      const rows = (arg) => {
        const value = resolve(arg)
        if (!value) return []
        const label = template.includes('{q}') ? `${name} ${String(arg || '').trim()}`.trim() : value
        return [{ label, desc, value, kind: 'literal' }]
      }
      commands.define({
        name,
        desc,
        placeholder,
        preview: (arg) => rows(arg),
        complete: async (arg) => rows(arg),
        delay: 30,
        run: (arg, item) => {
          const value = item && item.value ? item.value : resolve(arg)
          if (value) go(value, destination)
        },
      })
      customNames.push(name)
    }
  }

  /** Ask the engine for the rows this line means. Preview paints at once, completion replaces it. */
  function filter(text) {
    if (!open) return
    open.typed = text
    open.sel = 0
    clearTimeout(open.timer)
    const token = ++filterSeq
    const ctx = { destination: open.destination, mode: open.mode, rootPlaceholder: 'command' }
    open.field.placeholder = commands.placeholder(text, ctx)
    const seen = commands.preview(text, ctx)
    open.items = Array.isArray(seen) ? seen : []
    render()
    const run = async () => {
      try {
        const result = await commands.complete(text, ctx)
        if (!open || token !== filterSeq) return
        open.items = result && Array.isArray(result.items) ? result.items : []
        if (result && result.placeholder) open.field.placeholder = result.placeholder
        render()
      } catch (e) {
        if (!open || token !== filterSeq) return
        open.items = [{ label: `! ${e && e.message ? e.message : String(e)}`, desc: '', value: '', kind: 'error' }]
        render()
      }
    }
    const wait = commands.delay(text)
    if (wait > 0) open.timer = setTimeout(run, wait)
    else run()
  }

  /** Where the pick goes. `here` is this page; the browser process owns the other destinations
   * (`tab` = this window's new tab, `sidecar` = a new sidecar window). A local path is resolved by
   * the browser process (`$HOME` and cwd are its) before the destination is chosen. */
  function go(url, mode, local = false, raw = false) {
    const raw2 = String(url || '').trim()
    if (!raw2) return
    const route = (resolved) => {
      let target = resolved
      if (raw) {
        if (!/\.pdf(?:[?#]|$)/i.test(target)) {
          if (window.__skiff_message) window.__skiff_message('raw view is for PDF documents')
          return
        }
        target = target.includes('#') ? target + '&skiff-raw' : target + '#skiff-raw'
      }
      // The console is not a page that navigates (ADR-0006): an in-place open there lands beside it.
      if ((mode === 'here' || !mode) && location.protocol === 'skiff:' && location.host === 'panel') mode = 'tab'
      if (mode === 'tab') return tell('/tab_open', { url: target })
      if (mode === 'sidecar' || mode === 'window') return tell('/window_open', { url: target })
      location.assign(target)
    }
    if ((local && !/^[a-z][a-z0-9+.-]*:/i.test(raw2)) || looksLikePath(raw2)) {
      ask('/resolve_path', { path: raw2 }).then((answer) => {
        if (answer && answer.ok && answer.url) route(answer.url)
        else if (window.__skiff_message) {
          window.__skiff_message('cannot open ' + raw2 + ': ' + ((answer && answer.err) || 'no answer'))
        }
      })
      return
    }
    route(raw2)
  }

  /** Take a row. A command row fills its name + space into the line; any other row runs the line's command. */
  function accept(candidate) {
    if (!open || !candidate) return
    if (candidate.kind === 'error') return
    if (candidate.kind === 'command') {
      if (candidate.takesArg === false) {
        const ctx = { destination: open.destination, mode: open.mode }
        const line = candidate.value
        end()
        commands.run(line, null, ctx)
        return
      }
      const line = `${candidate.value} `
      open.field.value = line
      try {
        open.field.setSelectionRange(line.length, line.length)
      } catch (_) {}
      filter(line)
      return
    }
    const line = open.field.value
    const ctx = { destination: open.destination, mode: open.mode }
    // The session is over the moment Enter is pressed, whether it opens something or not: the browser
    // process holds the page's keys until it hears that, and a pick is not Esc's only neighbour here.
    end()
    commands.run(line, candidate, ctx)
  }

  function teardown() {
    if (!open) return
    // Drop focus before removing the field: a removed focused input may fire no focusout, and the
    // editable report would then keep the page's keys off for the life of the page.
    if (open.field && typeof open.field.blur === 'function') open.field.blur()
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
    try {
      return startPanel(mode)
    } catch (e) {
      teardown()
      document.getElementById('__skiff_omnibar')?.remove()
      document.getElementById('__skiff_omnibar_scroll')?.remove()
      tell('/session_done', {})
      if (window.__skiff_message) {
        window.__skiff_message(`omnibar failed: ${e && e.message ? e.message : String(e)}`)
      }
      return false
    }
  }

  function startPanel(mode) {
    const invocations = {
      open: { destination: 'here', prefill: 'open ' },
      tab: { destination: 'tab', prefill: 'new ' },
      sidecar: { destination: 'sidecar', prefill: 'new ' },
      window: { destination: 'sidecar', prefill: 'new ' },
      command: { destination: 'here', prefill: '' },
      console: { destination: 'here', prefill: 'console ' },
      pages: { destination: 'here', prefill: 'pages ' },
    }
    const invocation = invocations[mode] ||
      (typeof mode === 'string' && mode ? { destination: 'here', prefill: mode + ' ' } : invocations.command)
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
    // The placeholder is the command engine's answer for the line (address or search, section, …).
    field.style.cssText =
      `height:${skin.height}px;flex:0 0 auto;width:100%;box-sizing:border-box;padding:0 8px;` +
      `margin:0;border:0;outline:0;background:transparent;color:inherit;font:${skin.font}`

    const box = document.createElement('div')
    box.id = '__skiff_omnibar_box'
    box.style.cssText = 'flex:1 1 auto;min-height:0;overflow-y:auto'
    const list = document.createElement('div')
    box.appendChild(list)

    // The list's scrollbar: a thumb and nothing else — no track, no frame, no radius. Pseudo-element
    // rules cannot ride in an inline style, so the panel carries one scoped stylesheet.
    document.getElementById('__skiff_omnibar_scroll')?.remove()
    const scrollCss =
      `#__skiff_omnibar_box::-webkit-scrollbar{width:${skin.scrollbar}px;height:${skin.scrollbar}px;background:transparent}` +
      '#__skiff_omnibar_box::-webkit-scrollbar-track{background:transparent;border:none}' +
      `#__skiff_omnibar_box::-webkit-scrollbar-thumb{background:${tint(skin.fg, 0.45)};border:none;border-radius:0}` +
      '#__skiff_omnibar_box::-webkit-scrollbar-corner{background:transparent}'
    if (typeof window.__skiff_style === 'function') {
      window.__skiff_style('__skiff_omnibar_scroll', scrollCss)
    } else {
      const sheet = document.createElement('style')
      sheet.id = '__skiff_omnibar_scroll'
      sheet.textContent = scrollCss
      document.documentElement.appendChild(sheet)
    }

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

    open = {
      mode,
      destination: invocation.destination,
      root,
      field,
      list,
      items: [],
      sel: 0,
      typed: '',
      timer: 0,
      away,
      onKey,
    }
    document.addEventListener('mousedown', away, true)
    document.addEventListener('keydown', onKey, true)

    field.addEventListener('input', () => filter(field.value))
    field.addEventListener('keydown', (event) => {
      if (!open) return
      // Nothing typed into the bar is the page's: `d` and `e` are scroll keys out there.
      event.stopPropagation()
      // Alt+digit takes the first ten rows without moving the highlight; 0 is the tenth.
      if (event.altKey && /^[0-9]$/.test(event.key)) {
        event.preventDefault()
        const n = event.key === '0' ? 10 : Number(event.key)
        const item = open.items[n - 1]
        if (item) accept(item)
        return
      }
      if (event.key === 'Enter') {
        event.preventDefault()
        return accept(open.items[open.sel] || null)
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
          const item = open.items[0]
          if (item.kind === 'command') return accept(item)
          open.field.value = item.value || ''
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

    field.value = invocation.prefill
    field.focus()
    try {
      field.setSelectionRange(field.value.length, field.value.length)
    } catch (_) {}
    filter(field.value)
    tell('/session_ready', {})
    return 'ok'
  }

  window.__skiff_omnibar = start
})()
