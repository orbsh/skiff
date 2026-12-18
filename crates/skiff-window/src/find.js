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
::highlight(skiff-find-match) { background-color: #ffe58f; color: #1f1f1f; }
::highlight(skiff-find-current) { background-color: #ff9f1a; color: #111111; }
`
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
    if (window.CSS && window.CSS.highlights) {
      window.CSS.highlights.delete(MATCH_NAME)
      window.CSS.highlights.delete(CURRENT_NAME)
    }
  }

  function paint() {
    setCount()
    if (!ranges.length) {
      clearHighlights()
      return
    }
    if (typeof window.Highlight !== 'function' || !(window.CSS && window.CSS.highlights)) return
    const all = new window.Highlight()
    for (const range of ranges) all.add(range)
    const current = new window.Highlight(ranges[active])
    window.CSS.highlights.set(MATCH_NAME, all)
    window.CSS.highlights.set(CURRENT_NAME, current)
  }

  function scrollToActive() {
    const range = ranges[active]
    if (!range) return
    const node = range.startContainer
    const el = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement
    if (el && el.scrollIntoView) {
      el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'auto' })
    }
  }

  function visible(el, cache) {
    const chain = []
    let cur = el
    while (cur) {
      if (cache.has(cur)) {
        const known = cache.get(cur)
        for (const e of chain) cache.set(e, known)
        return known
      }
      const cs = getComputedStyle(cur)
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

  function collect(query) {
    const out = []
    if (!document.body || !query) return out
    const needle = query.toLowerCase()
    const cache = new Map()
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (!node.nodeValue || !node.nodeValue.trim()) return NodeFilter.FILTER_REJECT
        const parent = node.parentElement
        if (!parent || parent.closest(SKIP)) return NodeFilter.FILTER_REJECT
        if (!visible(parent, cache)) return NodeFilter.FILTER_REJECT
        return NodeFilter.FILTER_ACCEPT
      },
    })
    let node
    while ((node = walker.nextNode())) {
      const hay = node.nodeValue.toLowerCase()
      let at = 0
      while ((at = hay.indexOf(needle, at)) !== -1) {
        const range = document.createRange()
        range.setStart(node, at)
        range.setEnd(node, at + needle.length)
        out.push(range)
        at += needle.length
      }
    }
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
    const el = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement
    if (!el) return
    const cs = getComputedStyle(el)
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

  function updateSelection() {
    const range = ranges[active]
    if (!range) return
    const sel = window.getSelection()
    if (!sel) return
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
    const sel = window.getSelection()
    if (sel) sel.removeAllRanges()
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
