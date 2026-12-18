// `/`: the page's find bar. The page side is only the small box and its keys; the actual search is
// `CefBrowserHost::Find`, the browser's own find-in-page engine (it highlights all matches and
// scrolls the active one into view). Results come back through `window.__skiff_find_result`, called
// from the browser's FindHandler.
(() => {
  if (window.__skiff_find) return

  const CSS = `
.skiff-find { position: fixed; top: 8px; right: 8px; z-index: 2147483647;
  display: flex; align-items: center; gap: 4px; padding: 4px 6px;
  border-radius: 6px; background: oklch(0.2 0 0 / 0.92); color: #e6eef7;
  font: 12px/1.3 ui-monospace, SFMono-Regular, Menlo, monospace;
  box-shadow: 0 8px 24px oklch(0 0 0 / 0.35); }
.skiff-find input { width: 18em; max-width: 45vw; box-sizing: border-box; padding: 2px 6px;
  border: 1px solid oklch(1 0 0 / 0.25); border-radius: 4px;
  background: oklch(1 0 0 / 0.08); color: inherit; font: inherit; outline: none; }
.skiff-find input:focus { border-color: #ffd479; }
.skiff-find .fi-cnt { min-width: 5ch; text-align: center; opacity: 0.75;
  font-variant-numeric: tabular-nums; }
.skiff-find .fi-btn { all: unset; cursor: pointer; padding: 0 4px; opacity: 0.65; }
.skiff-find .fi-btn:hover { opacity: 1; }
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

  function send(body) {
    if (!window.__skiff_invoke) return
    window.__skiff_invoke(0, JSON.stringify({ verb: '/find', ...body }))
  }
  function stop() {
    if (!window.__skiff_invoke) return
    window.__skiff_invoke(0, JSON.stringify({ verb: '/find_stop' }))
  }

  let bar = null
  let input = null
  let countEl = null
  let text = ''

  function setCount(count, ordinal) {
    if (!countEl) return
    if (!count) {
      countEl.textContent = text ? '0/0' : ''
    } else {
      countEl.textContent = `${ordinal || 1}/${count}`
    }
  }
  window.__skiff_find_result = (count, ordinal) => setCount(count, ordinal)

  function close() {
    if (!bar) return
    const old = bar
    bar = null
    input = null
    countEl = null
    text = ''
    old.remove()
    if (onEsc) window.removeEventListener('keydown', onEsc, true)
    onEsc = null
    stop()
  }

  function step(forward) {
    if (!text) return
    send({ text, forward, find_next: true })
    if (input) input.focus()
  }

  let onEsc = null

  function show() {
    if (bar && !bar.isConnected) {
      bar = null
      input = null
      countEl = null
    }
    if (bar) {
      input.focus()
      input.select()
      return
    }
    style()
    bar = document.createElement('div')
    bar.id = 'skiff-find'
    bar.className = 'skiff-find'

    const prev = document.createElement('button')
    prev.className = 'fi-btn'
    prev.type = 'button'
    prev.title = 'previous match (Shift+Enter)'
    prev.textContent = '‹'
    prev.addEventListener('click', () => step(false))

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
    next.title = 'next match (Enter)'
    next.textContent = '›'
    next.addEventListener('click', () => step(true))

    const closeBtn = document.createElement('button')
    closeBtn.className = 'fi-btn'
    closeBtn.type = 'button'
    closeBtn.title = 'close (Esc)'
    closeBtn.textContent = '×'
    closeBtn.addEventListener('click', close)

    input.addEventListener('input', () => {
      text = input.value
      if (!text) {
        countEl.textContent = ''
        stop()
        return
      }
      send({ text, forward: true, find_next: false })
    })
    input.addEventListener('keydown', (event) => {
      event.stopPropagation()
      if (event.key === 'Enter') {
        event.preventDefault()
        step(!event.shiftKey)
      } else if (event.key === 'Escape') {
        event.preventDefault()
        close()
      }
    })

    bar.append(prev, input, countEl, next, closeBtn)
    ;(document.body || document.documentElement).appendChild(bar)
    onEsc = (event) => {
      if (event.key === 'Escape' && bar) {
        event.preventDefault()
        event.stopPropagation()
        close()
      }
    }
    window.addEventListener('keydown', onEsc, true)
    input.focus()
    input.select()
  }

  window.__skiff_find = () => {
    show()
    return true
  }
})()
