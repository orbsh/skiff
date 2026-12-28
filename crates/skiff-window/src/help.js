// `?`: the keymap overlay. The keyboard map is drawn from the daemon's `/keymap` (skiff-keys
// defaults with the config `keybindings` overrides folded in), so the order in `skiff-keys`, the
// browser's key handler and this page all describe the same bindings. Each key is split into
// modifier zones (base, Shift, Alt, Alt+Shift) coloured by function group; hovering a zone or a
// table entry links the two halves, a binding with `sequence` items marks the same keyboard on hover
// (the valid next keycaps get a gold ring; an opener key not in its own sequence is grayed; click
// pins it and leaving the keyboard area clears it); the labels below the
// keyboard are borderless two-column rows of keys -> action, and clicking a key in that list rebinds
// the action (Esc cancels; restore defaults drops the override row).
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
  function ask(verb, args = {}, budget = 1500) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke) return resolve(null)
      const id = window.__skiff_id()
      waiting.set(id, resolve)
      const body = { ...(args && typeof args === 'object' ? args : {}), verb }
      window.__skiff_invoke(id, JSON.stringify(body))
      setTimeout(() => {
        if (waiting.delete(id)) resolve(null)
      }, budget)
    })
  }

  let keymap = null
  let overlay = null
  let onKey = null
  let tipEl = null
  let statusEl = null
  let armed = null

  function load() {
    return ask('/keymap').then((answer) => {
      if (answer && Array.isArray(answer.bindings)) {
        keymap = answer
        if (overlay) render()
      } else if (answer && answer.ok === false) {
        setStatus(answer.err || 'cannot read the keymap')
      }
      return answer
    })
  }
  load()
  window.__skiff_help_poke = load

  function setStatus(text) {
    if (!statusEl) return
    statusEl.textContent = text || ''
  }

  function sameKeys(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false
    return true
  }

  function keySpec(ev) {
    if (ev.ctrlKey || ev.metaKey) return null
    let key = ev.key
    if (key === 'Shift' || key === 'Alt' || key === 'Control' || key === 'Meta') return null
    if (key === ' ') key = 'Space'
    if (key !== 'Space' && Array.from(key).length !== 1) return null
    if (ev.altKey) {
      if (ev.shiftKey && /^[a-zA-Z]$/.test(key)) return `Alt+Shift+${key.toLowerCase()}`
      if (/^[a-zA-Z]$/.test(key)) return `Alt+${key.toLowerCase()}`
      return `Alt+${key}`
    }
    return key
  }

  function cancelArm() {
    if (!armed) return
    if (armed.kind === 'switch') {
      armed.chip.textContent = armed.text
      armed.chip.classList.remove('arming')
    } else if (armed.temp) {
      armed.temp.remove()
    }
    armed = null
  }

  function armSwitch(binding, chip, keySpecText) {
    cancelArm()
    armed = { kind: 'switch', binding, chip, text: chip.textContent, oldKey: keySpecText, action: binding.action || '' }
    chip.textContent = 'press a key…'
    chip.classList.add('arming')
    if (tipEl) tipEl.style.display = 'none'
  }

  function armAdd(binding, keybox) {
    cancelArm()
    const temp = document.createElement('span')
    temp.className = 'help-key arming'
    temp.textContent = 'press a key…'
    const add = keybox.querySelector('.help-add')
    keybox.insertBefore(temp, add)
    armed = { kind: 'add', binding, temp, action: binding.action || '' }
    if (tipEl) tipEl.style.display = 'none'
  }

  function currentOverrides() {
    return keymap && keymap.overrides && typeof keymap.overrides === 'object' && !Array.isArray(keymap.overrides)
      ? { ...keymap.overrides }
      : {}
  }

  function clearActionOverrides(map, action) {
    for (const k of Object.keys(map)) {
      if (map[k] === action) delete map[k]
    }
  }

  async function writeKeymap(overrides) {
    setStatus('')
    const sorted = {}
    for (const k of Object.keys(overrides).sort()) sorted[k] = overrides[k]
    const reply = await ask('/setting_set', { key: 'keybindings', value: JSON.stringify(sorted) }, 5000)
    if (!reply || reply.ok === false) {
      setStatus((reply && reply.err) || 'cannot save keybindings')
      return
    }
    await load()
  }

  async function commitArm(spec) {
    if (!armed) return
    const state = armed
    const action = state.action
    cancelArm()
    const binding = state.binding
    const keysNow = Array.isArray(binding.keys) ? binding.keys.map(String) : []
    let next = keysNow.slice()
    if (state.kind === 'switch') {
      const idx = next.indexOf(state.oldKey)
      if (idx >= 0) next[idx] = spec
      else next.push(spec)
      next = next.filter((k, i) => next.indexOf(k) === i)
    } else if (!next.includes(spec)) {
      next.push(spec)
    }
    const map = currentOverrides()
    clearActionOverrides(map, action)
    const defaults = Array.isArray(binding.default) ? binding.default.map(String) : []
    if (!sameKeys(next, defaults)) {
      for (const k of next) map[k] = action
    }
    await writeKeymap(map)
  }

  async function resetGroup(groupRows) {
    cancelArm()
    const actions = new Set(groupRows.map((b) => b.action))
    const map = currentOverrides()
    const before = JSON.stringify(map)
    for (const k of Object.keys(map)) {
      if (actions.has(map[k])) delete map[k]
    }
    if (JSON.stringify(map) === before) return
    await writeKeymap(map)
  }

  async function resetKeybindings() {
    cancelArm()
    setStatus('')
    const reply = await ask('/setting_reset', { key: 'keybindings' }, 5000)
    if (!reply || reply.ok === false) {
      setStatus((reply && reply.err) || 'cannot restore keybindings')
      return
    }
    await load()
  }

  const panelCss = [
    'position:fixed', 'inset:0', 'z-index:2147483647',
    'display:flex', 'align-items:center', 'justify-content:center',
    'background:oklch(0 0 0 / 0.32)',
  ].join(';')
  const boxCss = [
    'width:min(940px, 94vw)', 'max-height:94vh', 'overflow:auto',
    'box-sizing:border-box', 'padding:8px 12px 10px', 'border-radius:6px',
    'background:oklch(0.2 0 0 / 0.94)', 'color:#e6eef7',
    'font:11.5px/1.35 ui-monospace, SFMono-Regular, Menlo, monospace',
    'box-shadow:0 12px 40px oklch(0 0 0 / 0.45)',
  ].join(';')
  const tipCss = [
    'position:fixed', 'display:none', 'z-index:2147483647', 'pointer-events:none',
    'max-width:340px', 'padding:6px 8px', 'border-radius:4px',
    'background:oklch(0.15 0 0 / 0.97)', 'color:#e6eef7',
    'font:12px/1.45 ui-monospace, SFMono-Regular, Menlo, monospace',
    'box-shadow:0 6px 24px oklch(0 0 0 / 0.5)',
  ].join(';')

  const GROUP_COLORS = {
    Modes: '#d79a35',
    Tabs: '#3b98a8',
    Move: '#6387cf',
    Page: '#5a9a6d',
    Windows: '#b56a96',
  }
  const FALLBACK_COLORS = ['#d79a35', '#3b98a8', '#6387cf', '#5a9a6d', '#b56a96', '#c48a5a', '#7f9b4b']
  const colorCache = new Map()
  function colorFor(group) {
    if (colorCache.has(group)) return colorCache.get(group)
    let color = GROUP_COLORS[group]
    if (!color) color = FALLBACK_COLORS[colorCache.size % FALLBACK_COLORS.length]
    colorCache.set(group, color)
    return color
  }
  function shade(hex, amount) {
    const n = parseInt(hex.slice(1), 16)
    const rgb = [(n >> 16) & 255, (n >> 8) & 255, n & 255]
    const target = amount < 0 ? 0 : 255
    const p = Math.abs(amount)
    return '#' + rgb.map((v) => Math.round(v + (target - v) * p).toString(16).padStart(2, '0')).join('')
  }
  function zoneFill(group, zone) {
    const base = colorFor(group)
    if (zone === 'base') return base
    if (zone === 'shift') return shade(base, 0.22)
    if (zone === 'alt') return shade(base, -0.24)
    return shade(base, 0.4)
  }

  // These behaviours are not in DEFAULTS (they are implemented around the key table), but they are
  // part of the key map the reader needs to see: a digit prefix and Alt+digit. They are fixed, not
  // rebindable rows.
  const EXTRA_ROWS = [
    {
      action: 'hintPrefix', group: 'Windows', label: 'hint into window instance',
      help: 'press a digit and then s: 0 = main, 1–9 = sidecar N; the digit waits in the status bar',
      keys: ['0–9s'],
    },
    {
      action: 'moveTo', group: 'Windows', label: 'move page to window',
      help: 'move the current page to window instance 0 (main) or N (sidecar N)',
      keys: ['Alt+0–9'],
    },
  ]
  const FIXED_ACTIONS = new Set(EXTRA_ROWS.map((row) => row.action))

  // Physical layout: [id, span]. 15 units per row. Unbound context keys are drawn plain gray.
  const ROWS = [
    [['`', 1], ['1', 1], ['2', 1], ['3', 1], ['4', 1], ['5', 1], ['6', 1], ['7', 1], ['8', 1], ['9', 1], ['0', 1], ['-', 1], ['=', 1], ['Backspace', 2]],
    [['Tab', 1.5], ['q', 1], ['w', 1], ['e', 1], ['r', 1], ['t', 1], ['y', 1], ['u', 1], ['i', 1], ['o', 1], ['p', 1], ['[', 1], [']', 1], ['\\', 1.5]],
    [['Caps', 1.75], ['a', 1], ['s', 1], ['d', 1], ['f', 1], ['g', 1], ['h', 1], ['j', 1], ['k', 1], ['l', 1], [';', 1], ["'", 1], ['Enter', 2.25]],
    [['Shift', 2.25], ['z', 1], ['x', 1], ['c', 1], ['v', 1], ['b', 1], ['n', 1], ['m', 1], [',', 1], ['.', 1], ['/', 1], ['Shift', 2.75]],
    [['Ctrl', 1.25], ['Alt', 1.5], ['Space', 8.5], ['Alt', 1.5], ['Ctrl', 2.25]],
  ]

  /** `"S"` -> key `s`, shift zone; `"?"` -> key `/`, shift zone; `"Alt+Shift+s"` -> key `s`, alt+shift. */
  function parseSpec(spec) {
    let text = String(spec || '').trim()
    let alt = false
    let shift = false
    for (;;) {
      if (text.startsWith('Alt+')) { alt = true; text = text.slice(4); continue }
      if (text.startsWith('Shift+')) { shift = true; text = text.slice(6); continue }
      break
    }
    if (!text) return null
    if (text === 'Space' || text === ' ') {
      return {
        physical: 'Space', display: 'Space', alt, shift,
        zone: alt && shift ? 'altShift' : alt ? 'alt' : shift ? 'shift' : 'base',
      }
    }
    if (text.length !== 1) return null
    let ch = text
    if (ch === '?') { shift = true; ch = '/' }
    else if (ch === ':') { shift = true; ch = ';' }
    else if (ch >= 'A' && ch <= 'Z') { shift = true; ch = ch.toLowerCase() }
    return {
      physical: ch, display: text, alt, shift,
      zone: alt && shift ? 'altShift' : alt ? 'alt' : shift ? 'shift' : 'base',
    }
  }

  function makeZones(rows) {
    const byKey = new Map()
    const add = (physical, zone, entry) => {
      if (!byKey.has(physical)) byKey.set(physical, {})
      const slots = byKey.get(physical)
      if (!slots[zone]) slots[zone] = []
      slots[zone].push(entry)
    }
    for (const b of rows) {
      if (!b || !Array.isArray(b.keys)) continue
      for (const spec of b.keys) {
        const parsed = parseSpec(spec)
        if (!parsed) continue
        add(parsed.physical, parsed.zone, {
          action: b.action, label: b.label || b.action, help: b.help || '',
          spec, display: parsed.display, group: b.group || 'Other',
        })
      }
    }
    for (let d = 0; d <= 9; d++) {
      const name = d === 0 ? 'main' : `sidecar ${d}`
      add(String(d), 'base', {
        action: 'hintPrefix', label: `hint into ${name}`,
        help: `press s after this digit to send the hint to ${name} (0 = main, 1–9 = sidecar N)`,
        spec: `${d}s`, display: String(d), group: 'Windows',
      })
      add(String(d), 'alt', {
        action: 'moveTo', label: `move page to ${name}`,
        help: `move the current page to ${name}`,
        spec: `Alt+${d}`, display: String(d), group: 'Windows',
      })
    }
    return byKey
  }

  function svgEl(tag, attrs) {
    const node = document.createElementNS('http://www.w3.org/2000/svg', tag)
    for (const key in attrs || {}) node.setAttribute(key, attrs[key])
    return node
  }

  function render() {
    if (!overlay) return
    cancelArm()
    const box = overlay.firstChild
    while (box.firstChild) box.removeChild(box.firstChild)
    if (tipEl) tipEl.style.display = 'none'
    const style = document.createElement('style')
    style.textContent = `
      .kb-wrap{position:relative;width:100%;max-width:560px;margin:0 auto 4px;user-select:none}
      .kb-svg{display:block;width:100%;height:auto;user-select:none}
      .kb-seq-ring{pointer-events:none;fill:#d7dee8;fill-opacity:.12;stroke:#d7dee8;stroke-width:2.2}
      .kb-wrap.kb-pinned .kb-seq-ring{fill:#ffd479;fill-opacity:.24;stroke:#ffd479}
      .kb-key.kb-seq-target{cursor:pointer}
      .kb-zone{cursor:default}
      .kb-zone.hot rect,.kb-zone.hot polygon{stroke:#fff;stroke-width:2.2;filter:brightness(1.2) drop-shadow(0 0 4px rgba(255,255,255,.55))}
      .help-box{scrollbar-width:thin;scrollbar-color:rgba(255,255,255,.28) transparent}
      .help-box::-webkit-scrollbar{width:4px;height:4px;background:transparent}
      .help-box::-webkit-scrollbar-track{background:transparent;border:none}
      .help-box::-webkit-scrollbar-thumb{background:rgba(255,255,255,.28);border:none;border-radius:0}
      .help-box::-webkit-scrollbar-corner{background:transparent}
      .help-table{display:flex;flex-direction:column;min-width:0}
      .help-group{display:flex;align-items:center;gap:5px;margin:7px 0 2px;color:#9fb0c2;font-weight:700;font-size:10px;line-height:1.2;letter-spacing:.06em;text-transform:uppercase}
      .help-group:first-child{margin-top:2px}
      .help-dot{width:7px;height:7px;border-radius:2px;display:inline-block;flex:0 0 auto}
      .help-group-reset{font:inherit;font-size:9.5px;font-weight:400;line-height:1.35;letter-spacing:0;text-transform:none;color:#8fa0b3;background:transparent;border:1px solid rgba(255,255,255,.16);border-radius:3px;padding:0 5px;cursor:pointer;margin-left:2px}
      .help-group-reset:hover{color:#e6eef7;background:rgba(255,255,255,.08)}
      .help-line{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 20px;align-items:start}
      .help-cell{display:grid;grid-template-columns:108px minmax(0,1fr);align-items:start;gap:3px 8px;padding:2px 5px;border-radius:4px;min-width:0}
      .help-cell.hot{background:rgba(255,255,255,.1)}
      .help-keybox{display:flex;align-items:center;gap:3px;flex-wrap:wrap;min-width:0}
      .help-key{display:inline-flex;align-items:center;color:#ffd479;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.24);border-radius:4px;padding:0 5px;font:inherit;font-size:11px;line-height:1.25;white-space:nowrap}
      button.help-key{cursor:pointer}
      button.help-key:hover{background:rgba(255,255,255,.12);border-color:rgba(255,255,255,.45)}
      .help-key.changed{color:#ffb347;border-color:rgba(255,180,80,.55)}
      .help-key.arming{color:#fff;border-color:#fff;background:rgba(255,255,255,.14)}
      .help-add{flex:0 0 auto;width:14px;height:14px;display:inline-flex;align-items:center;justify-content:center;padding:0;color:#9fb0c2;background:transparent;border:1px solid rgba(255,255,255,.2);border-radius:4px;font:inherit;font-size:11px;line-height:1;cursor:pointer;opacity:0;transition:opacity .12s}
      .help-cell:hover .help-add,.help-add:focus-visible{opacity:1}
      .help-add:hover{color:#fff;background:rgba(255,255,255,.12);border-color:rgba(255,255,255,.45)}
      .help-label{color:#e6eef7;font-size:11.5px;line-height:1.35;min-width:0;overflow-wrap:break-word}
      .help-reset{font:inherit;font-size:10px;color:#e6eef7;background:rgba(255,255,255,.08);border:1px solid rgba(255,255,255,.18);border-radius:4px;padding:1px 6px;cursor:pointer}
      .help-reset:hover{background:rgba(255,255,255,.16)}
      .help-status{color:#ff9b9b;font-size:10px}
    `
    box.appendChild(style)

    const head = document.createElement('div')
    head.style.cssText = 'display:flex;align-items:center;gap:8px;margin-bottom:4px;letter-spacing:.02em;font-size:11px'
    const title = document.createElement('span')
    title.textContent = 'keyboard shortcuts — click a key to switch · hover + to add · Esc or ? to close'
    title.style.cssText = 'opacity:.65;flex:1 1 auto'
    const status = document.createElement('span')
    status.className = 'help-status'
    statusEl = status
    const reset = document.createElement('button')
    reset.type = 'button'
    reset.className = 'help-reset'
    reset.textContent = 'restore defaults'
    reset.title = 'restore every binding to the default keymap'
    reset.addEventListener('click', (event) => {
      event.stopPropagation()
      void resetKeybindings()
    })
    head.append(title, status, reset)
    box.appendChild(head)
    if (!keymap || !Array.isArray(keymap.bindings)) {
      const loading = document.createElement('div')
      loading.textContent = 'loading…'
      box.appendChild(loading)
      return
    }

    const rows = keymap.bindings.slice()
    for (const extra of EXTRA_ROWS) rows.push(extra)
    const zonesByKey = makeZones(rows)
    const sequenceByAction = new Map()
    for (const b of rows) {
      if (b && Array.isArray(b.sequence) && b.sequence.length) sequenceByAction.set(b.action, b)
    }

    const clearHover = () => {
      for (const node of box.querySelectorAll('.kb-zone.hot, .help-cell.hot')) node.classList.remove('hot')
      if (tipEl) tipEl.style.display = 'none'
    }
    const placeTip = (event) => {
      if (!tipEl) return
      const rect = tipEl.getBoundingClientRect()
      let x = event.clientX + 12
      let y = event.clientY + 12
      if (x + rect.width > window.innerWidth - 8) x = event.clientX - rect.width - 12
      if (y + rect.height > window.innerHeight - 8) y = event.clientY - rect.height - 12
      tipEl.style.left = Math.max(4, x) + 'px'
      tipEl.style.top = Math.max(4, y) + 'px'
    }
    const showTip = (event, entry) => {
      if (!tipEl) return
      tipEl.replaceChildren()
      const title = document.createElement('div')
      title.textContent = `${entry.spec} — ${entry.label}`
      title.style.cssText = 'color:#ffd479;font-weight:700;margin-bottom:2px'
      const body = document.createElement('div')
      body.textContent = entry.help || ''
      body.style.cssText = 'color:#c8d4e0'
      tipEl.append(title, body)
      tipEl.style.display = 'block'
      placeTip(event)
    }
    const hoverZones = (action) => {
      for (const node of box.querySelectorAll(`.help-cell[data-action="${action}"]`)) node.classList.add('hot')
    }
    const hoverRows = (action) => {
      for (const node of box.querySelectorAll(`.kb-zone[data-action="${action}"]`)) node.classList.add('hot')
    }

    // ---- sequence hints on the same keyboard: keep every key in place, mark the opener label
    // gray, and draw a gold ring over each valid next key. Hover opens; leaving the opener key
    // clears unless the hint was pinned by a click (then leaving the keyboard clears it).
    const UNIT = 48, KH = 38, GAP = 4, RGAP = 6, PAD = 12
    const VB_W = PAD * 2 + 15 * UNIT
    const VB_H = PAD * 2 + ROWS.length * (KH + RGAP) - RGAP
    const kbWrap = document.createElement('div')
    kbWrap.className = 'kb-wrap'
    let subPinned = false
    let subOpenAction = ''
    let openerRect = null
    const subSequence = new Map()
    let subPrefix = ''
    let subHelp = ''
    let subTipZone = null
    const zoneEntries = new WeakMap()
    const keyNodes = new Map()
    const seqRings = []
    let seqGrayLabel = null
    let seqGrayFill = null
    const clearSubMarks = () => {
      subSequence.clear()
      subTipZone = null
      for (const ring of seqRings.splice(0)) ring.remove()
      if (seqGrayLabel) {
        seqGrayLabel.setAttribute('fill', seqGrayFill || '#ffffff')
        seqGrayLabel = null
        seqGrayFill = null
      }
      for (const node of keyNodes.values()) node.keyGroup.classList.remove('kb-seq-target')
    }
    const closeSub = () => {
      if (!subOpenAction) return
      subPinned = false
      subOpenAction = ''
      openerRect = null
      subPrefix = ''
      subHelp = ''
      kbWrap.classList.remove('kb-pinned')
      clearSubMarks()
      clearHover()
    }
    const pinSub = () => {
      if (!subOpenAction || subPinned) return
      subPinned = true
      kbWrap.classList.add('kb-pinned')
    }
    const openSub = (entry, rect) => {
      const binding = sequenceByAction.get(entry.action)
      if (!binding) return false
      subPinned = false
      subOpenAction = entry.action || ''
      openerRect = rect
      clearSubMarks()
      subPrefix = String(entry.display || entry.spec || '')
      subHelp = binding.help || ''
      const opener = parseSpec(entry.spec)
      const openerNode = opener && keyNodes.get(opener.physical)
      for (const item of binding.sequence) {
        const parsed = parseSpec(String(item.key ?? ''))
        const node = parsed && keyNodes.get(parsed.physical)
        if (!node) continue
        subSequence.set(parsed.physical, item)
        node.keyGroup.classList.add('kb-seq-target')
        const ring = svgEl('rect', {
          x: node.cap.getAttribute('x'), y: node.cap.getAttribute('y'),
          width: node.cap.getAttribute('width'), height: node.cap.getAttribute('height'),
          rx: 5, class: 'kb-seq-ring',
        })
        node.keyGroup.insertBefore(ring, node.label)
        seqRings.push(ring)
      }
      // Gray the opener label only when the opener itself is not a valid next key; when the
      // sequence defines it (yy), it is a normal candidate and keeps its normal label.
      if (openerNode && opener && !subSequence.has(opener.physical)) {
        seqGrayLabel = openerNode.label
        seqGrayFill = openerNode.label.getAttribute('fill')
        openerNode.label.setAttribute('fill', '#8b96a5')
      }
      return true
    }
    const sequenceTipFor = (physical) => {
      const item = subOpenAction ? subSequence.get(physical) : null
      if (!item) return null
      const spec = `${subPrefix}${item.key ?? ''}`
      return {
        spec,
        label: item.label || '',
        help: item.help || subHelp || `press ${spec}`,
      }
    }
    const hoverSequenceZone = (zone, event) => {
      if (!zone) {
        subTipZone = null
        clearHover()
        return
      }
      if (subTipZone === zone && tipEl && tipEl.style.display === 'block') {
        placeTip(event)
        return
      }
      subTipZone = zone
      clearHover()
      const info = zoneEntries.get(zone)
      const tip = info ? sequenceTipFor(info.physical) : null
      if (!tip) return
      zone.classList.add('hot')
      hoverZones(subOpenAction)
      showTip(event, tip)
    }
    kbWrap.addEventListener('click', (event) => {
      if (!subOpenAction) return
      event.stopPropagation()
      if (!subPinned) {
        pinSub()
        return
      }
      // Clicking while pinned unlocks: keep the selected (silver) hint only if the pointer is
      // still on the opener key; otherwise leaving the opener already means deselected.
      subPinned = false
      kbWrap.classList.remove('kb-pinned')
      const r = openerRect
      const inside =
        r &&
        event.clientX >= r.left && event.clientX <= r.right &&
        event.clientY >= r.top && event.clientY <= r.bottom
      if (!inside) closeSub()
    })
    kbWrap.addEventListener('pointerleave', closeSub)
    const openSequenceFromEvent = (event) => {
      if (subOpenAction) return
      const target = event.target
      const zone = target && target.closest ? target.closest('.kb-zone') : null
      if (!zone) return
      const info = zoneEntries.get(zone)
      if (!info) return
      if (openSub(info.entry, zone.getBoundingClientRect())) {
        subTipZone = null
        hoverSequenceZone(zone, event)
      }
    }
    const onKbMove = (event) => {
      if (!subOpenAction) {
        openSequenceFromEvent(event)
        return
      }
      const target = event.target
      const zone = target && target.closest ? target.closest('.kb-zone') : null
      hoverSequenceZone(zone, event)
      if (subPinned || !openerRect) return
      const inside =
        event.clientX >= openerRect.left &&
        event.clientX <= openerRect.right &&
        event.clientY >= openerRect.top &&
        event.clientY <= openerRect.bottom
      if (!inside) closeSub()
    }
    kbWrap.addEventListener('pointermove', onKbMove)
    kbWrap.addEventListener('mousemove', onKbMove)

    // ---- keyboard SVG -----------------------------------------------------
    const svg = svgEl('svg', {
      class: 'kb-svg', viewBox: `0 0 ${VB_W} ${VB_H}`,
      role: 'img', 'aria-label': 'keyboard shortcut map',
    })
    const addZone = (keyGroup, shape, entry) => {
      const g = svgEl('g', {
        class: 'kb-zone', 'data-action': entry.action,
        'aria-label': `${entry.spec}: ${entry.label}`,
      })
      g.appendChild(shape)
      const physical = keyGroup.getAttribute('data-key')
      zoneEntries.set(g, { entry, physical })
      const enter = (event) => {
        if (subOpenAction) {
          hoverSequenceZone(g, event)
          return
        }
        if (openSub(entry, g.getBoundingClientRect())) {
          subTipZone = null
          hoverSequenceZone(g, event)
          return
        }
        clearHover()
        subTipZone = null
        g.classList.add('hot')
        hoverZones(entry.action)
        showTip(event, entry)
      }
      g.addEventListener('pointerenter', enter)
      g.addEventListener('mouseenter', enter)
      g.addEventListener('pointermove', placeTip)
      g.addEventListener('pointerleave', () => {
        subTipZone = null
        clearHover()
      })
      keyGroup.appendChild(g)
    }

    ROWS.forEach((row, rowIndex) => {
      let col = 0
      const y = PAD + rowIndex * (KH + RGAP)
      for (const [id, span] of row) {
        const w = span * UNIT - GAP
        const x = PAD + col * UNIT
        col += span
        const keyGroup = svgEl('g', { class: 'kb-key', 'data-key': id })
        const cap = svgEl('rect', {
          x, y, width: w, height: KH, rx: 5, fill: '#1d2025', stroke: '#3b414a', 'stroke-width': 1,
        })
        keyGroup.appendChild(cap)
        const slots = zonesByKey.get(id) || {}
        const baseEntry = slots.base && slots.base[0]
        if (baseEntry) {
          addZone(keyGroup, svgEl('rect', {
            x, y, width: w, height: KH, rx: 5, fill: zoneFill(baseEntry.group, 'base'),
            stroke: '#596170', 'stroke-width': 1,
          }), baseEntry)
        }
        const corners = {
          shift: {
            points: `${x + w - 1.5},${y + 1.5} ${x + w - 1.5},${y + KH * 0.64} ${x + w * 0.46},${y + 1.5}`,
            glyph: (entry) => entry.display,
            glyphX: x + w - 6, glyphY: y + 13, anchor: 'end',
          },
          altShift: {
            points: `${x + 1.5},${y + 1.5} ${x + w * 0.54},${y + 1.5} ${x + 1.5},${y + KH * 0.64}`,
            glyph: () => '⌥⇧',
            glyphX: x + 5, glyphY: y + 12, anchor: 'start',
          },
          alt: {
            points: `${x + 1.5},${y + KH - 1.5} ${x + 1.5},${y + KH * 0.36} ${x + w * 0.54},${y + KH - 1.5}`,
            glyph: () => '⌥',
            glyphX: x + 5, glyphY: y + KH - 6, anchor: 'start',
          },
        }
        for (const zone of ['altShift', 'shift', 'alt']) {
          const entry = slots[zone] && slots[zone][0]
          if (!entry) continue
          const c = corners[zone]
          addZone(keyGroup, svgEl('polygon', {
            points: c.points, fill: zoneFill(entry.group, zone), stroke: '#596170', 'stroke-width': 0.8,
          }), entry)
          const mark = svgEl('text', {
            x: c.glyphX, y: c.glyphY, 'text-anchor': c.anchor, 'font-size': 8,
            fill: '#ffffff', 'font-family': 'ui-monospace, SFMono-Regular, Menlo, monospace',
            'pointer-events': 'none', opacity: 0.92,
          })
          mark.textContent = c.glyph(entry)
          keyGroup.appendChild(mark)
        }
        const label = svgEl('text', {
          x: x + w / 2, y: y + KH / 2 + (id === 'Space' ? 3.5 : 5),
          'text-anchor': 'middle', 'font-size': id === 'Space' ? 10 : (id.length > 1 ? 9 : 15),
          fill: baseEntry || Object.keys(slots).length ? '#ffffff' : '#8b96a5',
          'font-family': 'ui-monospace, SFMono-Regular, Menlo, monospace',
          'pointer-events': 'none',
        })
        label.textContent = id
        keyGroup.appendChild(label)
        keyNodes.set(id, { keyGroup, label, cap })
        svg.appendChild(keyGroup)
      }
    })
    kbWrap.append(svg)
    box.appendChild(kbWrap)

    // ---- borderless function -> keys table, two entries per line -----------
    // Same-family rows share a line: related bindings are read side by side, not as a long single
    // column. Actions absent from a pair (config overrides / unknown actions) fall through to the
    // leftovers at the end of their group.
    const pairsFor = {
      Modes: [
        ['index', 'indexSurfaces'], ['pages', 'command'], ['hint', 'hintTab'],
        ['hintTabBg', 'omnibarWindow'], ['omnibar', 'omnibarTab'], ['insert', 'help'],
      ],
      Tabs: [['nextTab', 'prevTab']],
      Move: [
        ['halfUp', 'halfDown'], ['pageUp', 'pageDown'], ['lineUp', 'lineDown'],
        ['columnLeft', 'columnRight'], ['top', 'bottom'],
      ],
      Page: [
        ['historyBack', 'historyForward'], ['reload', 'find'],
        ['exportMd', 'yank'], ['toggleMd', 'openSource'],
        ['close', 'closeUnread'], ['fillPassword', 'restoreClosed'],
      ],
      Reader: [['readerPrev', 'readerNext'], ['readerZoomIn', 'readerZoomOut'], ['readerToc', 'readerZoomReset']],
      Windows: [['hintPrefix', 'moveTo']],
    }
    const grouped = []
    const groupRows = new Map()
    for (const b of rows) {
      const groupName = b.group || 'Other'
      if (!groupRows.has(groupName)) {
        groupRows.set(groupName, [])
        grouped.push(groupName)
      }
      groupRows.get(groupName).push(b)
    }
    const table = document.createElement('div')
    table.className = 'help-table'
    box.appendChild(table)
    for (const groupName of grouped) {
      const groupList = groupRows.get(groupName)
      const h = document.createElement('div')
      h.className = 'help-group'
      const dot = document.createElement('span')
      dot.className = 'help-dot'
      dot.style.background = colorFor(groupName)
      h.append(dot, document.createTextNode(groupName))
      if (groupList.some((b) => !FIXED_ACTIONS.has(b.action))) {
        const groupReset = document.createElement('button')
        groupReset.type = 'button'
        groupReset.className = 'help-group-reset'
        groupReset.textContent = 'restore defaults'
        groupReset.title = `restore the ${groupName} bindings to the default keymap`
        groupReset.addEventListener('click', (event) => {
          event.stopPropagation()
          void resetGroup(groupList)
        })
        h.appendChild(groupReset)
      }
      table.appendChild(h)

      const byAction = new Map(groupList.map((b) => [b.action, b]))
      const used = new Set()
      const lines = []
      for (const pair of pairsFor[groupName] || []) {
        const line = []
        for (const action of pair) {
          const b = byAction.get(action)
          if (!b || used.has(action)) continue
          used.add(action)
          line.push(b)
        }
        if (line.length) lines.push(line)
      }
      const rest = groupList.filter((b) => !used.has(b.action))
      for (let i = 0; i < rest.length; i += 2) lines.push(rest.slice(i, i + 2))

      for (const line of lines) {
        const lineEl = document.createElement('div')
        lineEl.className = 'help-line'
        for (const b of line) {
          const cell = document.createElement('div')
          cell.className = 'help-cell'
          cell.dataset.action = b.action || ''
          const keyText = (b.keys || []).join(' / ') || '—'
          const editable = !FIXED_ACTIONS.has(b.action)
          const keybox = document.createElement('div')
          keybox.className = 'help-keybox'
          const changed = editable && !sameKeys(b.keys, b.default)
          const specs = Array.isArray(b.keys) ? b.keys.map(String) : []
          for (const spec of (specs.length ? specs : ['—'])) {
            const chip = document.createElement(editable ? 'button' : 'span')
            chip.className = 'help-key'
            if (editable && changed) chip.classList.add('changed')
            chip.textContent = spec
            if (editable) {
              chip.type = 'button'
              chip.setAttribute('aria-label', `${spec} — ${b.label || b.action}`)
              chip.addEventListener('click', (event) => {
                event.stopPropagation()
                armSwitch(b, chip, spec)
              })
            }
            keybox.appendChild(chip)
          }
          if (editable) {
            const add = document.createElement('button')
            add.type = 'button'
            add.className = 'help-add'
            add.textContent = '+'
            add.setAttribute('aria-label', `add another shortcut for ${b.label || b.action}`)
            add.addEventListener('click', (event) => {
              event.stopPropagation()
              armAdd(b, keybox)
            })
            keybox.appendChild(add)
          }
          const label = document.createElement('span')
          label.className = 'help-label'
          label.textContent = b.label || b.action
          cell.append(keybox, label)
          cell.addEventListener('pointerenter', (event) => {
            clearHover()
            cell.classList.add('hot')
            hoverRows(b.action || '')
            showTip(event, { spec: keyText, label: b.label || b.action, help: b.help || '' })
          })
          cell.addEventListener('pointermove', placeTip)
          cell.addEventListener('pointerleave', clearHover)
          lineEl.appendChild(cell)
        }
        table.appendChild(lineEl)
      }
    }
  }

  function close(notify) {
    if (!overlay) return
    cancelArm()
    if (onKey) window.removeEventListener('keydown', onKey, true)
    overlay.removeEventListener('click', onClick)
    overlay.remove()
    overlay = null
    onKey = null
    tipEl = null
    statusEl = null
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
    box.className = 'help-box'
    box.style.cssText = boxCss
    overlay.appendChild(box)
    tipEl = document.createElement('div')
    tipEl.className = 'help-tip'
    tipEl.style.cssText = tipCss
    overlay.appendChild(tipEl)
    document.documentElement.appendChild(overlay)
    onKey = (event) => {
      event.preventDefault()
      event.stopPropagation()
      if (armed) {
        if (event.key === 'Escape') {
          cancelArm()
          return
        }
        const spec = keySpec(event)
        if (!spec) return
        void commitArm(spec)
        return
      }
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
