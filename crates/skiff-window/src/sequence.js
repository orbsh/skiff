// The continuation menu for a key prefix (currently `y`): the browser process pushes the allowed
// next keys and their descriptions, and clears the menu when the next key arrives or the sequence
// times out. It is a renderer only — the keyboard state and the timeout live in the browser process.
(() => {
  if (window.__skiff_sequence) return
  let el = null
  let timer = 0

  function clear() {
    if (timer) {
      clearTimeout(timer)
      timer = 0
    }
    if (el) {
      el.remove()
      el = null
    }
  }

  function show(menu) {
    clear()
    if (!menu || !Array.isArray(menu.items) || !menu.items.length) return
    const box = document.createElement('div')
    box.id = '__skiff_sequence'
    box.style.cssText = [
      'position:fixed', 'left:50%', 'bottom:calc(var(--skiff-h,16px) + 10px)',
      'transform:translateX(-50%)', 'z-index:2147483646', 'display:flex',
      'flex-direction:column', 'gap:2px', 'min-width:148px', 'padding:5px 7px',
      'border-radius:6px', 'background:oklch(0.18 0 0 / 0.94)', 'color:#e6eef7',
      'border:1px solid rgba(255,255,255,.14)',
      'box-shadow:0 8px 28px oklch(0 0 0 / 0.45)',
      'font:12px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace',
      'pointer-events:none', 'user-select:none',
    ].join(';')
    for (const item of menu.items) {
      const row = document.createElement('div')
      row.style.cssText = 'display:flex;align-items:center;gap:8px;white-space:nowrap'
      const key = document.createElement('span')
      key.textContent = String(item.key || '')
      key.style.cssText = [
        'display:inline-flex', 'justify-content:center', 'align-items:center',
        'min-width:16px', 'padding:0 5px', 'border-radius:3px',
        'border:1px solid rgba(255,255,255,.28)', 'background:rgba(255,255,255,.04)',
        'color:#ffd479', 'font-size:11px', 'line-height:1.35',
      ].join(';')
      const label = document.createElement('span')
      label.textContent = String(item.label || '')
      label.style.cssText = 'color:#e6eef7;font-size:12px;line-height:1.35'
      row.append(key, label)
      box.appendChild(row)
    }
    ;(document.body || document.documentElement).appendChild(box)
    el = box
    const wait = Number(menu.timeout)
    if (wait > 0) {
      timer = setTimeout(() => {
        timer = 0
        if (el === box) {
          box.remove()
          el = null
        }
      }, wait)
    }
  }

  window.__skiff_sequence = show
  window.__skiff_sequence_clear = clear
})()
