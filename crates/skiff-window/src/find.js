// `/`: the page's find bar and in-page search.
//
// The search itself lives here rather than in `CefBrowserHost::Find`: CEF finds text inside the
// chrome skiff injects into the page (the bottom status bar is the reported case), with no way to
// exclude a subtree. Walking the page's own text nodes lets us skip every skiff-injected root,
// highlight through the CSS Custom Highlight API (no DOM mutation) and keep every key under our
// control. Search mode types normally (n/p are input characters); Enter enters selection mode,
// where n/p move the native selection between matches and Enter accepts/closes; Esc closes and
// restores the selection and scroll positions from before the search.
(() => {
  if (window.__skiff_find) return

  const HIGHLIGHT_CSS = `
::highlight(skiff-find-match) { background-color: #ffe58f; color: #1f1f1f; }
::highlight(skiff-find-current) { background-color: #ff9f1a; color: #111111; }
`
  const CSS = `
.skiff-find { position: fixed; top: 8px; right: 8px; z-index: 2147483647;
  display: flex; align-items: center; gap: 4px; padding: 4px 6px;
  border-radius: 6px; background: var(--skiff-find-bg, oklch(0.956 0.055 96.2 / 0.62));
  color: var(--skiff-find-fg, oklch(0.344 0.007 48.5));
  font: 12px/1.3 ui-monospace, SFMono-Regular, Menlo, monospace;
  -webkit-backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  backdrop-filter: blur(var(--skiff-blur, 12px)) saturate(1.4);
  box-shadow: 0 8px 24px oklch(0 0 0 / 0.22); }
.skiff-find input { width: 18em; max-width: 45vw; box-sizing: border-box; padding: 2px 6px;
  border: 1px solid color-mix(in oklab, currentColor 28%, transparent); border-radius: 4px;
  background: color-mix(in oklab, currentColor 7%, transparent); color: inherit; font: inherit; outline: none; }
.skiff-find input:focus { border-color: oklch(0.65 0.15 70); }
.skiff-find[data-mode="select"] input { opacity: 0.65; border-color: transparent; cursor: default; }
.skiff-find .fi-cnt { min-width: 5ch; text-align: center; opacity: 0.75;
  font-variant-numeric: tabular-nums; }
.skiff-find .fi-btn { all: unset; cursor: pointer; padding: 0 4px; opacity: 0.65; }
.skiff-find .fi-btn:hover { opacity: 1; }
` + HIGHLIGHT_CSS
  function style() {
    if (typeof window.__skiff_style === 'function') {
      window.__skiff_style('skiff-find', CSS)
      return
    }
    const node = document.createElement('style')
    node.id = 'skiff-find-style'
    node.textContent = CSS
    ;(document.head || document.documentElement).appendChild(node)
  }
  // Child documents (EPUB chapters in same-origin iframes) need their own highlight rules; the
  // top page's stylesheet does not reach into them.
  function ensureHighlightStyle(doc) {
    if (!doc || doc === document) return
    if (doc.getElementById('skiff-find-style')) return
    const node = doc.createElement('style')
    node.id = 'skiff-find-style'
    node.textContent = HIGHLIGHT_CSS
    ;(doc.head || doc.documentElement).appendChild(node)
  }

  // Every DOM tree skiff injects into a page is excluded from the search. Statusbar / statusui
  // are the visible ones; the rest keep their own text out of the hit list too.
  const SKIP = [
    'script', 'style', 'noscript', 'template', 'textarea', 'select', 'option',
    '#skiff-bar-root', '#skiff-find', '.skiff-find', '.skiff-ui', '[id^="__skiff_"]',
  ].join(',')

  const MATCH_NAME = 'skiff-find-match'
  const CURRENT_NAME = 'skiff-find-current'

  let bar = null
  let input = null
  let countEl = null
  let text = ''
  let ranges = []
  let active = 0
  let selectMode = false
  let selGuard = null
  let onKey = null
  let saved = null
  let painted = new Map()
  let lastSelectDoc = null

  function setCount() {
    if (!countEl) return
    if (!text) {
      countEl.textContent = ''
    } else if (!ranges.length) {
      countEl.textContent = '0/0'
    } else {
      countEl.textContent = `${active + 1}/${ranges.length}`
    }
  }

  function clearHighlights() {
    for (const [doc, win] of painted) {
      if (win && win.CSS && win.CSS.highlights) {
        win.CSS.highlights.delete(MATCH_NAME)
        win.CSS.highlights.delete(CURRENT_NAME)
      }
    }
    painted = new Map()
  }

  function paint() {
    setCount()
    clearHighlights()
    if (!ranges.length) return
    const activeRange = ranges[active]
    const activeWin = activeRange && activeRange.__skiffWin
    const groups = new Map()
    for (const range of ranges) {
      const doc = range.__skiffDoc || document
      let list = groups.get(doc)
      if (!list) {
        list = []
        groups.set(doc, list)
      }
      list.push(range)
    }
    for (const [doc, list] of groups) {
      const win = doc.defaultView || window
      if (typeof win.Highlight !== 'function' || !(win.CSS && win.CSS.highlights)) continue
      const all = new win.Highlight()
      for (const range of list) all.add(range)
      win.CSS.highlights.set(MATCH_NAME, all)
      if (doc === (activeRange && (activeRange.__skiffDoc || document))) {
        const current = new win.Highlight(activeRange)
        win.CSS.highlights.set(CURRENT_NAME, current)
      }
      painted.set(doc, win)
    }
    void activeWin
  }

  // The chain of nested same-origin frames holding `targetDoc` (top document not included).
  function frameChain(targetDoc, doc = document, chain = []) {
    if (!doc || !doc.querySelectorAll) return null
    for (const frame of doc.querySelectorAll('iframe')) {
      let childDoc = null
      try {
        childDoc = frame.contentDocument
      } catch (_) {}
      if (!childDoc) continue
      const next = chain.concat([frame])
      if (childDoc === targetDoc) return next
      const deeper = frameChain(targetDoc, childDoc, next)
      if (deeper) return deeper
    }
    return null
  }

  function scrollToActive() {
    const range = ranges[active]
    if (!range) return
    const node = range.startContainer
    const doc = range.__skiffDoc || document
    const el = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement
    if (!el) return
    if (doc === document) {
      if (el.scrollIntoView) el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'auto' })
      return
    }
    // A hit inside a chapter iframe: measure it in the top document and scroll the outer reader.
    const chain = frameChain(doc)
    if (!chain) return
    let top = 0
    for (const frame of chain) top += frame.getBoundingClientRect().top
    const rect = el.getBoundingClientRect ? el.getBoundingClientRect() : { top: 0 }
    const target = window.scrollY + top + rect.top - Math.min(120, window.innerHeight / 4)
    window.scrollTo({ top: Math.max(0, target), behavior: 'auto' })
  }

  function visible(el, cache, win) {
    const chain = []
    let cur = el
    while (cur) {
      if (cache.has(cur)) {
        const known = cache.get(cur)
        for (const e of chain) cache.set(e, known)
        return known
      }
      const cs = (win || window).getComputedStyle(cur)
      const hidden = cur.hidden || cs.display === 'none' || cs.visibility === 'hidden' ||
        cs.visibility === 'collapse' || cs.opacity === '0'
      chain.push(cur)
      if (hidden) {
        for (const e of chain) cache.set(e, false)
        return false
      }
      cur = cur.parentElement
    }
    for (const e of chain) cache.set(e, true)
    return true
  }

  function collectIn(doc, win, needle, out, cache, depth = 0) {
    if (!doc || !doc.body || depth > 4) return
    const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (!node.nodeValue || !node.nodeValue.trim()) return NodeFilter.FILTER_REJECT
        const parent = node.parentElement
        if (!parent || parent.closest(SKIP)) return NodeFilter.FILTER_REJECT
        if (!visible(parent, cache, win)) return NodeFilter.FILTER_REJECT
        return NodeFilter.FILTER_ACCEPT
      },
    })
    let node
    let found = false
    while ((node = walker.nextNode())) {
      const hay = node.nodeValue.toLowerCase()
      let at = 0
      while ((at = hay.indexOf(needle, at)) !== -1) {
        const range = doc.createRange()
        range.setStart(node, at)
        range.setEnd(node, at + needle.length)
        range.__skiffDoc = doc
        range.__skiffWin = win
        out.push(range)
        found = true
        at += needle.length
      }
    }
    if (found) ensureHighlightStyle(doc)
    // Same-origin iframes (EPUB chapters): search them in document order as well.
    for (const frame of doc.querySelectorAll('iframe')) {
      if (frame.closest(SKIP)) continue
      let childDoc = null
      try {
        childDoc = frame.contentDocument
      } catch (_) {}
      if (!childDoc) continue
      collectIn(childDoc, childDoc.defaultView || win, needle, out, new Map(), depth + 1)
    }
  }

  function collect(query) {
    const out = []
    if (!document.body || !query) return out
    const needle = query.toLowerCase()
    collectIn(document, window, needle, out, new Map())
    return out
  }

  function refresh(resetActive) {
    if (!text) {
      ranges = []
      active = 0
      clearHighlights()
      setCount()
      return
    }
    ranges = collect(text)
    if (!ranges.length) {
      active = 0
      clearHighlights()
      setCount()
      return
    }
    if (resetActive || active >= ranges.length) active = 0
    paint()
    scrollToActive()
  }

  // Some pages (WeChat sets it on the whole page) inherit `user-select: none`, which lets a Range
  // be added but leaves `selection.toString()` empty and paints nothing. The active match's own
  // parent gets a temporary inline `user-select: text` while it is selected, then the previous
  // inline value comes back when the selection moves on. On accept it stays, so the selected text
  // is still really selected/copyable after the bar closes.
  function clearSelGuard() {
    if (!selGuard) return
    const { el, us, usImp, wus, wusImp } = selGuard
    if (us) el.style.setProperty('user-select', us, usImp)
    else el.style.removeProperty('user-select')
    if (wus) el.style.setProperty('-webkit-user-select', wus, wusImp)
    else el.style.removeProperty('-webkit-user-select')
    selGuard = null
  }

  function protectRange(range) {
    clearSelGuard()
    const node = range.startContainer
    const doc = range.__skiffDoc || document
    const win = doc.defaultView || window
    const el = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement
    if (!el) return
    const cs = win.getComputedStyle(el)
    if (cs.userSelect !== 'none' && cs.webkitUserSelect !== 'none') return
    selGuard = {
      el,
      us: el.style.getPropertyValue('user-select'),
      usImp: el.style.getPropertyPriority('user-select'),
      wus: el.style.getPropertyValue('-webkit-user-select'),
      wusImp: el.style.getPropertyPriority('-webkit-user-select'),
    }
    el.style.setProperty('user-select', 'text', 'important')
    el.style.setProperty('-webkit-user-select', 'text', 'important')
  }

  function clearDocSelection(doc) {
    const win = doc && (doc.defaultView || window)
    const sel = win && win.getSelection && win.getSelection()
    if (sel) sel.removeAllRanges()
  }

  function updateSelection() {
    const range = ranges[active]
    if (!range) return
    const doc = range.__skiffDoc || document
    const win = doc.defaultView || window
    const sel = win.getSelection()
    if (!sel) return
    if (lastSelectDoc && lastSelectDoc !== doc) clearDocSelection(lastSelectDoc)
    lastSelectDoc = doc
    sel.removeAllRanges()
    protectRange(range)
    try { sel.addRange(range.cloneRange()) } catch (e) { /* match left the document */ }
  }

  function enterSelectMode() {
    if (!ranges.length || selectMode) return
    selectMode = true
    if (bar) bar.dataset.mode = 'select'
    if (input) {
      input.readOnly = true
      input.blur()
    }
    paint()
    updateSelection()
  }

  function exitSelectMode() {
    selectMode = false
    if (bar) bar.dataset.mode = 'search'
    if (input) input.readOnly = false
    clearDocSelection(lastSelectDoc || document)
    if (lastSelectDoc !== document) clearDocSelection(document)
    lastSelectDoc = null
    clearSelGuard()
  }

  function step(delta) {
    if (!ranges.length) return
    active = (active + delta + ranges.length) % ranges.length
    paint()
    scrollToActive()
    if (selectMode) updateSelection()
    else if (input) input.focus({ preventScroll: true })
  }

  function saveSelection() {
    const sel = window.getSelection()
    const out = []
    if (!sel) return out
    for (let i = 0; i < sel.rangeCount; i++) out.push(sel.getRangeAt(i).cloneRange())
    return out
  }

  function restoreSelection(savedRanges) {
    const sel = window.getSelection()
    if (!sel) return
    sel.removeAllRanges()
    for (const range of savedRanges) {
      try { sel.addRange(range) } catch (e) { /* range no longer in the document */ }
    }
  }

  function snapshot() {
    const scrolls = []
    for (const el of document.querySelectorAll('*')) {
      if (el.scrollTop || el.scrollLeft) scrolls.push([el, el.scrollTop, el.scrollLeft])
    }
    return {
      x: window.scrollX,
      y: window.scrollY,
      scrolls,
      sel: saveSelection(),
      active: document.activeElement,
    }
  }

  function restoreSnapshot(snap) {
    restoreSelection(snap.sel)
    for (const [el, top, left] of snap.scrolls) {
      if (el.isConnected) {
        el.scrollTop = top
        el.scrollLeft = left
      }
    }
    window.scrollTo(snap.x, snap.y)
    if (snap.active && snap.active.focus && snap.active.isConnected) {
      try { snap.active.focus({ preventScroll: true }) } catch (e) { /* not focusable */ }
    }
  }

  function teardown() {
    clearHighlights()
    if (lastSelectDoc && lastSelectDoc !== document) clearDocSelection(lastSelectDoc)
    lastSelectDoc = null
    if (onKey) window.removeEventListener('keydown', onKey, true)
    onKey = null
    if (bar) bar.remove()
    bar = null
    input = null
    countEl = null
    text = ''
    ranges = []
    active = 0
    selectMode = false
  }

  function cancel() {
    const snap = saved
    saved = null
    clearSelGuard()
    teardown()
    if (snap) restoreSnapshot(snap)
  }

  function accept() {
    if (!ranges.length) return
    if (selectMode) updateSelection()
    saved = null
    teardown()
  }

  function show() {
    if (bar && !bar.isConnected) {
      clearSelGuard()
      teardown()
      saved = null
    }
    if (bar) {
      if (selectMode) exitSelectMode()
      input.focus()
      input.select()
      return
    }
    saved = snapshot()
    style()
    bar = document.createElement('div')
    bar.id = 'skiff-find'
    bar.className = 'skiff-find'
    bar.dataset.mode = 'search'

    const prev = document.createElement('button')
    prev.className = 'fi-btn'
    prev.type = 'button'
    prev.title = 'previous match (p)'
    prev.textContent = '‹'
    prev.addEventListener('mousedown', (event) => event.preventDefault())
    prev.addEventListener('click', () => step(-1))

    input = document.createElement('input')
    input.className = 'fi'
    input.type = 'text'
    input.spellcheck = false
    input.placeholder = 'find in page'
    input.setAttribute('aria-label', 'find in page')

    countEl = document.createElement('span')
    countEl.className = 'fi-cnt'

    const next = document.createElement('button')
    next.className = 'fi-btn'
    next.type = 'button'
    next.title = 'next match (n)'
    next.textContent = '›'
    next.addEventListener('mousedown', (event) => event.preventDefault())
    next.addEventListener('click', () => step(1))

    const closeBtn = document.createElement('button')
    closeBtn.className = 'fi-btn'
    closeBtn.type = 'button'
    closeBtn.title = 'close (Esc)'
    closeBtn.textContent = '×'
    closeBtn.addEventListener('click', cancel)

    input.addEventListener('input', () => {
      if (selectMode) return
      text = input.value
      refresh(true)
    })
    input.addEventListener('keydown', (event) => {
      if (event.isComposing) return
      event.stopPropagation()
      if (event.key === 'Enter') {
        event.preventDefault()
        if (selectMode) accept()
        else enterSelectMode()
      } else if (event.key === 'Escape') {
        event.preventDefault()
        cancel()
      } else if (selectMode && event.key === 'n' && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault()
        step(1)
      } else if (selectMode && event.key === 'p' && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault()
        step(-1)
      }
    })

    bar.append(prev, input, countEl, next, closeBtn)
    ;(document.body || document.documentElement).appendChild(bar)
    onKey = (event) => {
      if (!bar || event.isComposing) return
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        cancel()
        return
      }
      if (event.target === input) return
      if (selectMode) {
        if (event.key === 'n' && !event.ctrlKey && !event.metaKey && !event.altKey) {
          event.preventDefault()
          step(1)
        } else if (event.key === 'p' && !event.ctrlKey && !event.metaKey && !event.altKey) {
          event.preventDefault()
          step(-1)
        } else if (event.key === 'Enter') {
          event.preventDefault()
          accept()
        } else if (event.key === '/') {
          event.preventDefault()
          exitSelectMode()
          input.focus()
          input.select()
        }
        return
      }
      if (event.key === 'Enter') {
        event.preventDefault()
        enterSelectMode()
      } else if (event.key === '/') {
        event.preventDefault()
        input.focus()
        input.select()
      }
    }
    window.addEventListener('keydown', onKey, true)
    input.focus()
    input.select()
  }

  window.__skiff_find = () => {
    show()
    return true
  }
})()
