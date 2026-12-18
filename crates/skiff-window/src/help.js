// `?`: the keymap overlay. The table is the daemon's `/keymap` (skiff-keys defaults with the
// config `keybindings` overrides folded in), so the page, the console's keys page and the browser's
// key handler all describe the same bindings.
(() => {
  if (window.__skiff_help) return

  const waiting = new Map()
  if (window.__skiff_on_answer) {
    window.__skiff_on_answer((id, payload) => {
      const answer = waiting.get(id)
      if (!answer) return
      waiting.delete(id)
      answer(payload)
    })
  }
  function ask(verb, budget = 1500) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke) return resolve(null)
      const id = window.__skiff_id()
      waiting.set(id, resolve)
      window.__skiff_invoke(id, JSON.stringify({ verb }))
      setTimeout(() => {
        if (waiting.delete(id)) resolve(null)
      }, budget)
    })
  }

  let keymap = null
  let overlay = null
  let onKey = null

  function load() {
    ask('/keymap').then((answer) => {
      if (answer && Array.isArray(answer.bindings)) {
        keymap = answer
        if (overlay) render()
      }
    })
  }
  load()
  window.__skiff_help_poke = load

  const panelCss = [
    'position:fixed', 'inset:0', 'z-index:2147483647',
    'display:flex', 'align-items:center', 'justify-content:center',
    'background:oklch(0 0 0 / 0.32)',
  ].join(';')
  const boxCss = [
    'max-width:min(760px, 88vw)', 'max-height:78vh', 'overflow:auto',
    'box-sizing:border-box', 'padding:14px 18px 10px', 'border-radius:6px',
    'background:oklch(0.2 0 0 / 0.94)', 'color:#e6eef7',
    'font:12px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace',
    'box-shadow:0 12px 40px oklch(0 0 0 / 0.45)',
  ].join(';')

  function render() {
    if (!overlay) return
    const box = overlay.firstChild
    while (box.firstChild) box.removeChild(box.firstChild)
    const head = document.createElement('div')
    head.textContent = 'keyboard shortcuts — Esc or ? to close'
    head.style.cssText = 'opacity:.65;margin-bottom:8px;letter-spacing:.02em'
    box.appendChild(head)
    if (!keymap || !Array.isArray(keymap.bindings)) {
      const loading = document.createElement('div')
      loading.textContent = 'loading…'
      box.appendChild(loading)
      return
    }
    let group = null
    for (const b of keymap.bindings) {
      if (b.group && b.group !== group) {
        group = b.group
        const h = document.createElement('div')
        h.textContent = group
        h.style.cssText = 'margin:10px 0 3px;padding-bottom:2px;border-bottom:1px solid oklch(1 0 0 / 0.16);color:#9fb0c2;font-weight:700'
        box.appendChild(h)
      }
      const row = document.createElement('div')
      row.style.cssText = 'display:flex;gap:10px;align-items:baseline;padding:2px 0'
      const keys = document.createElement('span')
      keys.style.cssText = 'flex:0 0 10.5em;color:#ffd479'
      keys.textContent = (b.keys || []).join(' / ') || '—'
      const label = document.createElement('span')
      label.style.cssText = 'flex:0 0 14em;color:#e6eef7'
      label.textContent = b.label || b.action
      const help = document.createElement('span')
      help.style.cssText = 'flex:1 1 auto;color:#aebbc9'
      help.textContent = b.help || ''
      row.append(keys, label, help)
      box.appendChild(row)
    }
  }

  function close(notify) {
    if (!overlay) return
    if (onKey) window.removeEventListener('keydown', onKey, true)
    overlay.removeEventListener('click', onClick)
    overlay.remove()
    overlay = null
    onKey = null
    if (notify && window.__skiff_invoke) {
      window.__skiff_invoke(0, JSON.stringify({ verb: '/session_done' }))
    }
  }

  function onClick(event) {
    if (event.target === overlay) close(true)
  }

  function show() {
    if (overlay) return
    overlay = document.createElement('div')
    overlay.id = '__skiff_help'
    overlay.style.cssText = panelCss
    overlay.addEventListener('click', onClick)
    const box = document.createElement('div')
    box.style.cssText = boxCss
    overlay.appendChild(box)
    document.documentElement.appendChild(overlay)
    onKey = (event) => {
      event.preventDefault()
      event.stopPropagation()
      if (event.key === 'Escape' || event.key === '?') close(true)
    }
    window.addEventListener('keydown', onKey, true)
    render()
    if (!keymap) load()
    if (window.__skiff_invoke) {
      window.__skiff_invoke(0, JSON.stringify({ verb: '/session_ready' }))
    }
  }

  window.__skiff_help = () => {
    if (overlay) {
      close(true)
      return true
    }
    show()
    return true
  }
  window.__skiff_help_active = () => !!overlay
})()
