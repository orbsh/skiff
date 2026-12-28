// Skiff's link hints, ported from mudra's content script.
//
// Installed with every page context (ipc.rs), not injected on the keypress: the label pool and the
// label's glass are config reads, and a script that only exists for the length of one press has
// nowhere to keep the answer. `__skiff_hint("instance", N, explicit)` is the entry point for `s`
// and its digit prefix: N is the target window instance (0 = main, 1..9 = sidecar N), and
// `explicit` says whether a digit named it. `__skiff_hint("tab" | "tab-bg")` are `S` and
// `Alt+Shift+s`. The browser process is the only thing that can make a tab or a window (ADR-0006).
//
// The behaviour is mudra's, key for key. Codes are laid out one character wide until the pool runs out
// and only then two, so no code is the prefix of another and a typed character either narrows the set
// or is the answer. A label sits at the centre of the thing it names: a chip at a tile's top-left reads
// as belonging to whatever is above it. Typing narrows the set instead of being a sequence that must
// be finished, Backspace steps back out, and a code that is the whole of what was typed fires at once.
(() => {
  if (window.__skiff_hint) return

  const HINT_ATTR = 'data-skiff-hint'

  // What the platform says is interactive. Text fields are included so a hint can take the caret
  // there (insert mode), the same destination `i` reaches. The second pass in `clickable` reads what
  // the web actually is: a styled div with a pointer cursor and a click handler is a button in
  // everything but name.
  const EXPLICIT = 'a[href], button, input, textarea, select, [contenteditable=""], [contenteditable=true], [contenteditable=plaintext-only], [role=button], [onclick]'

  // Physical keyboard halves for one-handed hints. Hints are Latin keycaps, so the sides follow the
  // standard US layout: digits 1-5 and the left letter columns vs 6-0 and the right columns. Shifted
  // symbols are included so a configured pool can use them; any character not mapped to a side is
  // dropped in one-hand mode rather than guessed onto a hand.
  const LEFT_HAND = new Set('`12345qwertasdfgzxcvb~!@#$%QWERTASDFGZXCVB'.split(''))
  const RIGHT_HAND = new Set('67890-=yuiop[]\\hjkl;\'nm,./^&*()_+YUIOP{}|HJKL:"NM<>?'.split(''))
  const DEFAULT_POOL = 'asdfghjkl;qwertyuiopzxcv'

  // The label's own tokens, from `hint { … }` in config.kdl. The defaults are what a cold config
  // means, so a page whose config read never lands still draws labels worth reading.
  const skin = {
    chars: DEFAULT_POOL,
    hand: 'both',
    size: 14,
    fg: '#e6eef7',
    bg: 'oklch(0.277 0 0)',
    opacity: 0.42,
    ring: 'oklch(0.277 0 0 / 0.45)',
    ringWidth: 1,
    blur: 12,
    upper: false,
  }

  let session = null // { root, nodes, typed, mode, pool }

  /** The usable pool for a hand mode: `both` is the configured string unchanged; `left`/`right`
   *  filters it to characters physically on that hand while preserving its order. If filtering
   *  leaves fewer than two keys, fall back to the default pool filtered the same way so a session
   *  can always paint. */
  function poolFor(chars, hand) {
    const base = chars && chars.length > 1 ? chars : DEFAULT_POOL
    if (hand !== 'left' && hand !== 'right') return base
    const allowed = hand === 'left' ? LEFT_HAND : RIGHT_HAND
    const filtered = Array.from(base).filter((ch) => allowed.has(ch)).join('')
    if (filtered.length > 1) return filtered
    return hand === 'left' ? 'asdfgqwertzxcv' : 'hjkl;yuiop'
  }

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
  function ask(verb, body, budget = 800) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke) return resolve(null)
      // The page's one id source, never a counter of this script's own: every consumer in the page
      // hears every answer, so two counters are two consumers stealing each other's.
      const id = window.__skiff_id()
      waiting.set(id, resolve)
      window.__skiff_invoke(id, JSON.stringify({ verb, ...body }))
      setTimeout(() => {
        if (waiting.delete(id)) resolve(null)
      }, budget)
    })
  }

  /** Fire and forget: a hint taken is not a request whose answer anyone reads. */
  function tell(verb, body) {
    if (window.__skiff_invoke) window.__skiff_invoke(0, JSON.stringify({ verb, ...body }))
  }

  // One read per page, at install, because the press has to paint at once: a round trip on the
  // keystroke is a tick of nothing happening, and the keys a hint uses are the keys typed into it.
  // The browser pokes this on a config write, so the next press paints with the new numbers.
  function applyConfig(answer) {
    const c = answer && answer.config
    if (!c) return
    if (typeof c.hintChars === 'string' && c.hintChars.length > 1) skin.chars = c.hintChars
    if (c.hintHand === 'both' || c.hintHand === 'left' || c.hintHand === 'right') skin.hand = c.hintHand
    if (typeof c.hintFontSize === 'number') skin.size = c.hintFontSize
    if (typeof c.hintOpacity === 'number') skin.opacity = c.hintOpacity
    if (typeof c.hintBlur === 'number') skin.blur = c.hintBlur
    if (typeof c.hintBorderWidth === 'number') skin.ringWidth = c.hintBorderWidth
    if (typeof c.hintBg === 'string' && c.hintBg.trim()) skin.bg = c.hintBg
    if (typeof c.hintBorderColor === 'string' && c.hintBorderColor.trim()) skin.ring = c.hintBorderColor
    // `auto` is a decision, not a colour: it means "whichever of black and white clears the tint",
    // which CSS cannot ask. A background this cannot read (oklch included) keeps the light default,
    // which is what a dark default tint wants anyway.
    skin.fg = c.hintFg && c.hintFg.trim() && c.hintFg.trim() !== 'auto' ? c.hintFg : readable(skin.bg) || skin.fg
    skin.upper = c.hintTextUpper === true
  }
  ask('/config').then(applyConfig)
  window.__skiff_hint_poke = () => {
    ask('/config').then(applyConfig)
  }

  /** Black or white, whichever has the higher contrast against a colour background. */
  function readable(bg) {
    const text = String(bg || '').trim()
    let rgb = null
    const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(text)
    if (hex) {
      const h = hex[1].length === 3 ? hex[1].split('').map((c) => c + c).join('') : hex[1]
      const n = parseInt(h, 16)
      rgb = [(n >> 16) & 255, (n >> 8) & 255, n & 255]
    } else {
      const call = /^rgba?\(([^)]+)\)$/i.exec(text)
      if (call) rgb = call[1].split(',').slice(0, 3).map(Number)
    }
    if (!rgb || rgb.some((v) => !Number.isFinite(v))) {
      // oklch()/hsl()/named colours: let the browser paint one pixel and read it back.
      try {
        const canvas = document.createElement('canvas')
        canvas.width = 1
        canvas.height = 1
        const ctx = canvas.getContext('2d', { willReadFrequently: true })
        if (ctx) {
          ctx.clearRect(0, 0, 1, 1)
          ctx.fillStyle = '#000000'
          ctx.fillStyle = text
          ctx.fillRect(0, 0, 1, 1)
          const d = ctx.getImageData(0, 0, 1, 1).data
          if (d[3] > 0) rgb = [d[0], d[1], d[2]]
        }
      } catch { /* canvas unavailable: fall through */ }
    }
    if (!rgb || rgb.some((v) => !Number.isFinite(v))) return null
    const lin = rgb.map((v) => {
      const s = v / 255
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4)
    })
    const l = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
    return 1.05 / (l + 0.05) >= (l + 0.05) / 0.05 ? '#ffffff' : '#000000'
  }

  // ---- what a reader could mean ----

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

  /** Every element under a root, shadow roots included: a WebUI page keeps its controls in there and
   * a `document.querySelectorAll` reports no links on a page full of them. */
  function deepAll(selector, root = document) {
    const out = [...root.querySelectorAll(selector)]
    for (const el of root.querySelectorAll('*')) {
      if (el.shadowRoot) out.push(...deepAll(selector, el.shadowRoot))
    }
    return out
  }

  /** All same-origin documents reachable from `doc` (itself and any nested frames), with the chain
   * of frame elements between them and the top page. EPUB chapters are same-origin iframes. */
  function collectDocs(doc, chain, out, depth = 0) {
    if (!doc || depth > 4) return
    out.push({ doc, frames: chain })
    for (const frame of doc.querySelectorAll('iframe')) {
      let child = null
      try {
        child = frame.contentDocument
      } catch (_) {}
      if (!child) continue
      collectDocs(child, chain.concat([frame]), out, depth + 1)
    }
  }

  /** An element's box in top-page viewport coordinates. */
  function projectRect(el, frames) {
    const box = el.getBoundingClientRect()
    let left = box.left
    let top = box.top
    for (const frame of frames || []) {
      const r = frame.getBoundingClientRect()
      left += r.left
      top += r.top
    }
    return { left, top, width: box.width, height: box.height, right: left + box.width, bottom: top + box.height }
  }

  /** The element's rect and style when it is painted and on screen, else null. */
  function onScreen(el, frames) {
    // Skiff's own chrome is not the page: the rail and the scrollbar are pixels a hint cannot take
    // you to.
    if (el.closest && el.closest('[id^="__skiff_"]')) return null
    const rect = projectRect(el, frames)
    if (rect.width <= 0 || rect.height <= 0) return null
    const win = (el.ownerDocument && el.ownerDocument.defaultView) || window
    const style = win.getComputedStyle(el)
    if (style.visibility === 'hidden' || style.display === 'none') return null
    if (rect.bottom <= 0 || rect.top >= innerHeight) return null
    return { rect, style }
  }

  /** Every target a reader could mean, in document order. */
  function clickable() {
    const out = []
    const docs = []
    collectDocs(document, [], docs)
    for (const { doc, frames } of docs) {
      const taken = new Set()
      for (const el of deepAll(EXPLICIT, doc)) {
        if (!onScreen(el, frames)) continue
        out.push({ el, frames })
        taken.add(el)
      }
      const pointer = []
      for (const el of deepAll('*', doc)) {
        if (taken.has(el)) continue
        const seen = onScreen(el, frames)
        if (!seen || seen.style.cursor !== 'pointer') continue
        pointer.push(el)
      }
      const chain = new Set(pointer)
      for (const el of pointer) {
        // The outermost of a pointer chain only: the span inside a tile is the same target as the
        // tile, and two labels on one click is a coin flip.
        if (el.parentElement && chain.has(el.parentElement)) continue
        // A wrapper holding a real control is not the target — the control is.
        if (el.querySelector(EXPLICIT)) continue
        // An icon with no text counts only when something says what it is.
        if (!(el.innerText || '').trim() && !el.getAttribute('aria-label') && !el.title) continue
        out.push({ el, frames })
      }
    }
    return out
  }

  /** One character wide first, then two, and so on: the cheap keys go to the first targets. */
  function codes(n, pool) {
    const out = []
    for (let len = 1; out.length < n; len++) {
      const total = Math.pow(pool.length, len)
      for (let i = 0; i < total && out.length < n; i++) {
        let text = ''
        let value = i
        for (let k = 0; k < len; k++) {
          text = pool[value % pool.length] + text
          value = Math.floor(value / pool.length)
        }
        out.push(text)
      }
    }
    return out
  }

  // ---- the labels ----

  /** The glass every label wears, in one string: tint at `opacity`, frost at `blur`, a ring for the
   * edge. Without the ring a translucent label on a similarly lit page has no edge to read. */
  function labelCss() {
    return (
      'position:fixed;transform:translate(-50%,-50%);' +
      `font:${skin.size}px/1.1 ui-monospace,SFMono-Regular,monospace;` +
      `color:${skin.fg};background:${tint(skin.bg, skin.opacity)};` +
      (skin.blur > 0
        ? `-webkit-backdrop-filter:blur(${skin.blur}px);backdrop-filter:blur(${skin.blur}px);`
        : '') +
      (skin.ringWidth > 0 ? `box-shadow:0 0 0 ${skin.ringWidth}px ${skin.ring};` : '') +
      (skin.upper ? 'text-transform:uppercase;' : '') +
      'padding:0 2px;border-radius:3px;white-space:pre'
    )
  }

  /** Paint where the label belongs: the centre of its target, so it never claims the wrong row. */
  function place(node) {
    const box = projectRect(node.el, node.frames)
    node.label.style.left = `${Math.max(0, box.left + box.width / 2)}px`
    node.label.style.top = `${Math.max(0, box.top + box.height / 2)}px`
  }

  /** The typed part of a code is marked, so the narrowing shows on the page and not only in which
   * labels are left. */
  function repaint() {
    const { nodes, typed } = session
    for (const node of nodes) {
      const on = node.code.startsWith(typed)
      node.label.style.display = on ? '' : 'none'
      if (!on) continue
      node.head.textContent = node.code.slice(0, typed.length)
      node.tail.textContent = node.code.slice(typed.length)
    }
  }

  function remove() {
    if (!session) return
    window.removeEventListener('keydown', session.onKey, true)
    window.removeEventListener('scroll', session.onMove, true)
    window.removeEventListener('resize', session.onMove)
    document.removeEventListener('click', session.onClick, true)
    for (const doc of session.docs || []) {
      if (doc === document) continue
      doc.removeEventListener('click', session.onClick, true)
      const win = doc.defaultView
      if (win) {
        win.removeEventListener('keydown', session.onKey, true)
        win.removeEventListener('scroll', session.onMove, true)
        win.removeEventListener('resize', session.onMove)
      }
    }
    session.root.remove()
    session = null
  }

  /** The session is over. The browser process hears it through the same verb mudra's bar used, or it
   * would keep the page's keys to itself for the life of the page. */
  function done() {
    const open = !!session
    remove()
    if (open) tell('/session_done', {})
  }

  /** Where a hint can send what it found: this page, this window's new tab (foreground or
   *  background), a chosen window instance (`0` = main, `N` = sidecar N; `explicit` = the reader
   *  typed the digit, so a live row is moved there rather than only raised), or a new window when
   *  the label was typed with an uppercase (Shifted) letter. */
  function follow(url, dest) {
    if (dest.kind === 'window') {
      return tell('/window_open', { url })
    }
    if (dest.kind === 'tab' || dest.kind === 'tab-bg') {
      const body = { url }
      if (dest.kind === 'tab-bg') body.background = true
      return tell('/tab_open', body)
    }
    if (dest.kind === 'instance') {
      return tell('/open_in', { url, instance: dest.instance, explicit: dest.explicit })
    }
    // A same-page anchor and an aborted session: stay where the reader is.
    location.assign(url)
  }

  /** A ring over the target for a beat: a div tile's answer is a click, and a click that changes the
   * page invisibly leaves the reader unsure which thing they hit. */
  function ring(el, frames) {
    const box = projectRect(el, frames)
    const mark = document.createElement('div')
    mark.style.cssText =
      'position:fixed;pointer-events:none;z-index:2147483647;border-radius:2px;' +
      `border:2px solid ${skin.fg};box-shadow:0 0 0 2px ${tint(skin.bg, 0.6)};` +
      `left:${box.left}px;top:${box.top}px;width:${box.width}px;height:${box.height}px`
    document.documentElement.appendChild(mark)
    setTimeout(() => mark.remove(), 180)
  }

  function scrollIntoView(el, frames) {
    const doc = el.ownerDocument || document
    if (doc === document) {
      if (el.scrollIntoView) el.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      return
    }
    const box = projectRect(el, frames)
    if (box.top < 0 || box.bottom > innerHeight) {
      window.scrollTo({ top: Math.max(0, window.scrollY + box.top - 80), behavior: 'auto' })
    }
  }

  function activate(el, dest, frames) {
    // A text field is an insert-mode destination, not a click: focus it so the caret and the
    // insert-mode status colour both happen, exactly as `i` does.
    if (window.__skiff_is_text_field && window.__skiff_is_text_field(el)) {
      done()
      scrollIntoView(el, frames)
      ring(el, frames)
      if ((el.ownerDocument || document) !== document) el.focus()
      else if (window.__skiff_focus_element) window.__skiff_focus_element(el)
      else el.focus()
      return
    }
    const anchor = el.closest('a')
    const href = anchor && anchor.href
    // A page row in the index names a store row: take it by page_id instead of opening its raw url in
    // a second tab (which minted a duplicate row the index then showed twice). `s` / `Ns` goes
    // through /open_in with the target instance: the browser raises a live row's own window (moving
    // it when the digit named another instance), or opens a closed row in the chosen window.
    const rowId = anchor && anchor.getAttribute && Number(anchor.getAttribute('data-skiff-page-id') || 0)
    if (rowId) {
      done()
      ring(el, frames)
      if (dest.kind === 'window') {
        tell('/window_open', { url: href || '', page_id: rowId })
      } else if (dest.kind === 'tab-bg') {
        tell('/tab_open', { url: href || '', page_id: rowId, background: true })
      } else if (dest.kind === 'tab') {
        tell('/tab_open', { url: href || '', page_id: rowId })
      } else {
        tell('/open_in', {
          url: href || '',
          page_id: rowId,
          instance: dest.instance,
          explicit: dest.explicit,
        })
      }
      return
    }
    const doc = el.ownerDocument || document
    const loc = (doc.defaultView || window).location
    // A same-page anchor is a jump, not a page: no tab, no window, whatever the destination. Only
    // the top document takes this path; frame links fall through to a click so the frame's own
    // handlers (the EPUB reader's spine jump) run.
    const jump =
      doc === document && href && anchor.hash && anchor.pathname === loc.pathname && anchor.search === loc.search
    done()
    // A hint can sit half off the edge of what it names: bring the thing fully in before it goes away.
    scrollIntoView(el, frames)
    if (href && jump && dest.kind === 'instance' && !dest.explicit) return void (location.hash = anchor.hash)
    if (href && /^https?:/i.test(href)) return follow(href, dest)
    // Anything else — a div tile, a button — means "click me", and a click is how that is said.
    ring(el, frames)
    el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))
  }

  function start(arg, target, explicit) {
    remove()
    let dest
    if (arg === 'instance') {
      const n = Number(target)
      dest = { kind: 'instance', instance: Number.isFinite(n) && n >= 0 ? n : 0, explicit: !!explicit }
    } else if (arg === 'tab' || arg === 'tab-bg') {
      dest = { kind: arg }
    } else {
      dest = { kind: 'instance', instance: 0, explicit: false }
    }
    const entries = clickable()
    // No labels to draw is a finished session, not a claim on the keyboard: tell the browser so it
    // can let the page's ordinary keys back in immediately.
    if (!entries.length) {
      tell('/session_done', {})
      return 'no clickable elements'
    }
    const pool = poolFor(skin.chars, skin.hand)
    const list = codes(entries.length, pool)

    const root = document.createElement('div')
    root.id = '__skiff_hints'
    root.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483646'
    const css = labelCss()
    const nodes = entries.map(({ el, frames }, i) => {
      const label = document.createElement('span')
      label.setAttribute(HINT_ATTR, list[i])
      label.style.cssText = css
      const head = document.createElement('span')
      // The typed prefix carries the weight: it is what the reader has committed to.
      head.style.fontWeight = '700'
      const tail = document.createElement('span')
      tail.textContent = list[i]
      label.appendChild(head)
      label.appendChild(tail)
      root.appendChild(label)
      const node = { el, frames, code: list[i], label, head, tail }
      place(node)
      return node
    })
    document.documentElement.appendChild(root)

    const docs = []
    collectDocs(document, [], docs)
    session = { root, nodes, typed: '', cases: [], dest, pool, onKey, onClick, docs: docs.map((d) => d.doc) }

    // Uppercase letters are the new-window destination: lowercase follows the session's own
    // destination, while any uppercase letter in the typed code sends the target to a new window.
    const typedDest = () => (session.cases.some(Boolean) ? { kind: 'window' } : session.dest)

    function paint() {
      const typed = session.typed
      const hits = session.nodes.filter((n) => n.code.startsWith(typed))
      // The code that is the whole of what was typed is the answer: no longer code has it as a prefix.
      if (typed && hits.length === 1 && hits[0].code === typed) return activate(hits[0].el, typedDest(), hits[0].frames)
      // Nothing matches: the session ends rather than sitting there swallowing keys that cannot land.
      if (!hits.length) return done()
      repaint()
    }

    function onKey(event) {
      // Every key is ours while the labels are up: `d` and `e` scroll the page otherwise, and a label
      // key that also scrolled would move the thing it points at.
      event.preventDefault()
      event.stopPropagation()
      if (event.key === 'Escape') return done()
      if (event.key === 'Backspace') {
        session.typed = session.typed.slice(0, -1)
        session.cases.pop()
        return repaint()
      }
      // Lowercase picks the session's destination; the same label typed as an uppercase letter
      // opens it in a new window. Canonical codes stay lowercase; the pool is the lookup.
      if (event.key.length !== 1) return
      const raw = event.key
      const lower = raw.toLowerCase()
      const upper = raw !== lower
      const ch = session.pool.includes(lower) ? lower : session.pool.includes(raw) ? raw : null
      if (!ch) return
      session.typed += ch
      session.cases.push(upper && ch === lower)
      paint()
    }

    // A click with the labels up means THAT label. The labels take no pointer events, so the click
    // lands on the page element underneath, whose own `target=_blank` would otherwise win the
    // argument.
    function onClick(event) {
      if (event.button !== 0 || !session) return
      const target = event.target && event.target.nodeType === 1 ? event.target : event.target?.parentElement
      const hit = target && session.nodes.find((n) => n.el === target || n.el.contains(target))
      if (!hit) return
      event.preventDefault()
      event.stopPropagation()
      activate(hit.el, session.dest, hit.frames)
    }

    // A viewport that moved or resized under the labels: every position is now a lie.
    const onMove = () => {
      if (session) for (const node of session.nodes) place(node)
    }
    window.addEventListener('scroll', onMove, true)
    window.addEventListener('resize', onMove)
    window.addEventListener('keydown', onKey, true)
    document.addEventListener('click', onClick, true)
    // Same-origin child documents (EPUB chapters) get their own key and click listeners: events
    // fired inside a frame do not cross into the top page.
    for (const doc of session.docs) {
      if (doc === document) continue
      doc.addEventListener('click', onClick, true)
      const win = doc.defaultView
      if (win) {
        win.addEventListener('keydown', onKey, true)
        win.addEventListener('scroll', onMove, true)
        win.addEventListener('resize', onMove)
      }
    }
    session.onKey = onKey
    session.onClick = onClick
    session.onMove = onMove
    tell('/session_ready', {})
    return 'ok'
  }

  window.__skiff_hint = start
})()
