// The page's status bar: a fixed strip at the bottom of every tracked page.
//
// Left-to-right: the page's title (or url), the hover/message slot, the tag pill, the action
// cluster (read mark, pin, importance, urgency and aversion fuses), and the scroll position. The read mark is
// unread/read only; pinning is its own control. Both write the same verbs the console rows use, so a
// change made here lands in the console through the daemon's delta, and a change made there lands
// here through `__skiff_page_delta`. A page the store does not track (an extension page) gets no
// bar: the strip is for a row, not chrome. The console gets its own compact bottom-right bar
// (`mountConsole`: width:max-content) with the transient message and the index's `.tree` scroll
// percentage; its keyboard scroll keys reach `.tree` through `scroll.js`'s `scroller`.
//
// The widget cluster is the shared Solid widgets (built from crates/skiff-panel/ui/src/widgets.ts and
// injected as window.SkiffWidgets); statusui.js paints the strip's skin, and this file owns the bar,
// its config tokens, the verbs, and the page state.
(() => {
  if (window.__skiff_statusbar) return

  const DEFAULTS = {
    statusFont: '12px monospace',
    statusHeight: 16,
    statusFg: 'oklch(0.51 0 0)',
    statusBg: 'oklch(0 0 0 / 0.1)',
    insertFg: 'auto',
    insertBg: 'oklch(0.62 0.17 145 / 0.85)',
    statusBlur: 12,
    statusActions: true,
    cmdBg: 'oklch(0.956 0.055 96.2)',
    cmdFg: 'oklch(0.344 0.007 48.5)',
    cmdOpacity: 0.62,
    findBg: 'oklch(0.956 0.055 96.2)',
    findFg: 'oklch(0.344 0.007 48.5)',
    findOpacity: 0.62,
    hintPrefixBg: 'oklch(0.38 0.12 250)',
    hintPrefixTimeout: 3500,
    consoleRowTagPath: false,
  }

  let cfg = { ...DEFAULTS }
  let uiLang = 'en'
  const t = (en, zh) => (uiLang === 'zh' ? zh : en)
  let page = null
  let tags = []
  let pageId = 0
  let el = null
  let bar = null
  let titleEl = null
  let msgEl = null
  let tagsEl = null
  let leftEl = null
  let prefixEl = null
  let proxyEl = null
  let scrollEl = null
  let ui = null
  let tagUi = null
  let proxyRules = []
  let browserProxy = ''
  let sig = ''
  let hint = ''
  let link = ''
  let picker = null
  let commentCard = null
  let commentAnchor = null
  let commentEditing = false
  let commentHover = false
  let commentHideT = 0
  let commentSaving = false
  let consoleBar = null
  let consoleMsgEl = null
  let consolePrefixEl = null
  let consoleProxyEl = null
  let consoleScrollEl = null
  let consoleHint = ''
  let prefix = ''
  let prefixT = 0
  let insertMode = window.__skiff_editable === true
  let message = ''
  let messageT = 0

  // The middle slot is the one status line a page has: background notices and key results land here
  // (mudra's `_flash`), with a timeout so the hover hint is readable again afterwards. Defined
  // before the bar mounts so a message that arrives during boot is kept and painted once it does.
  function flashMessage(text) {
    const next = String(text == null ? '' : text).trim()
    if (messageT) {
      clearTimeout(messageT)
      messageT = 0
    }
    message = next
    if (next) {
      messageT = setTimeout(() => {
        messageT = 0
        message = ''
        paintMessage()
      }, 2500)
    }
    paintMessage()
  }
  window.__skiff_message = flashMessage

  function paintMode() {
    const mode = insertMode ? 'insert' : 'normal'
    if (bar) bar.dataset.mode = mode
    if (consoleBar) consoleBar.dataset.mode = mode
  }
  window.addEventListener('skiff-insert', (event) => {
    insertMode = !!(event && event.detail)
    paintMode()
  })

  // ---- colours -------------------------------------------------------------
  // Same reasoning as mudra's bar: canvas gives the browser's own sRGB answer for oklch(), so a
  // hand-written parser is not needed for the exotic syntaxes. "auto" is resolved here.
  let _canvas = null
  function parseColor(c) {
    const s = String(c || '').trim().toLowerCase()
    const hex = s.match(/^#([0-9a-f]{3,8})$/)
    if (hex) {
      let h = hex[1]
      if (h.length === 3 || h.length === 4) h = h.split('').map((x) => x + x).join('')
      if (h.length < 6) return null
      return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16))
    }
    const fn = s.match(/^rgba?\(([^)]+)\)$/)
    if (fn) {
      const parts = fn[1].split(/[,\s/]+/).filter(Boolean).map(parseFloat)
      if (parts.length < 3 || parts.slice(0, 3).some(Number.isNaN)) return null
      return parts.slice(0, 3)
    }
    if (!s || !window.CSS || !CSS.supports('color', s)) return null
    const ctx = (_canvas ||= (() => {
      const c = document.createElement('canvas')
      c.width = 1
      c.height = 1
      return c.getContext('2d', { willReadFrequently: true })
    })())
    if (!ctx) return null
    ctx.clearRect(0, 0, 1, 1)
    ctx.fillStyle = '#000000'
    ctx.fillStyle = s
    ctx.fillRect(0, 0, 1, 1)
    const d = ctx.getImageData(0, 0, 1, 1).data
    return d[3] === 0 ? null : [d[0], d[1], d[2]]
  }
  function readableFg(bg) {
    const rgb = parseColor(bg)
    if (!rgb) return 'oklch(1 0 0)'
    const lin = rgb.map((v) => {
      const x = v / 255
      return x <= 0.03928 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4)
    })
    const L = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
    return 1.05 / (L + 0.05) >= (L + 0.05) / 0.05 ? 'oklch(1 0 0)' : 'oklch(0 0 0)'
  }
  function fgFor(bg, fg) {
    return !fg || fg === 'auto' ? readableFg(bg) : fg
  }
  function withAlpha(color, a) {
    const rgb = parseColor(color)
    const n = parseFloat(a)
    if (!rgb || Number.isNaN(n)) return color
    return `rgba(${rgb.join(',')},${Math.max(0, Math.min(1, n))})`
  }
  // Same rule as the console (`http::wants_full_path`): true or the word "full" asks for the whole
  // tag path; everything else is the leaf-only default.
  function wantsFullPath(v) {
    return v === true || (typeof v === 'string' && v.toLowerCase() === 'full')
  }

  // ---- verbs ---------------------------------------------------------------
  const waiting = new Map()
  if (window.__skiff_on_answer) {
    window.__skiff_on_answer((id, payload) => {
      const answer = waiting.get(id)
      if (!answer) return
      waiting.delete(id)
      answer(payload)
    })
  }
  function ask(verb, body = {}, budget = 2000) {
    return new Promise((resolve) => {
      if (!window.__skiff_invoke) return resolve(null)
      const id = window.__skiff_id()
      waiting.set(id, resolve)
      window.__skiff_invoke(id, JSON.stringify({ verb, ...body }))
      setTimeout(() => {
        if (waiting.delete(id)) resolve(null)
      }, budget)
    })
  }

  // ---- config tokens -------------------------------------------------------
  function inject() {
    let st = document.getElementById('skiff-status-style')
    const css = [
      ':root{',
      `--skiff-bar-bg:${cfg.statusBg};--skiff-bar-fg:${fgFor(cfg.statusBg, cfg.statusFg)};`,
      `--skiff-insert-bg:${cfg.insertBg};--skiff-insert-fg:${fgFor(cfg.insertBg, cfg.insertFg)};`,
      `--skiff-h:${cfg.statusHeight}px;--skiff-font:${cfg.statusFont};`,
      `--skiff-blur:${cfg.statusBlur}px;`,
      `--skiff-cmd-bg:${withAlpha(cfg.cmdBg, cfg.cmdOpacity)};--skiff-cmd-fg:${cfg.cmdFg};` +
      `--skiff-find-bg:${withAlpha(cfg.findBg, cfg.findOpacity)};--skiff-find-fg:${cfg.findFg};` +
      `--skiff-prefix-bg:${cfg.hintPrefixBg};--skiff-prefix-fg:${fgFor(cfg.hintPrefixBg, 'auto')};`,
      '}',
      '#skiff-bar{background:var(--skiff-bar-bg);color:var(--skiff-bar-fg);',
      'height:var(--skiff-h);font:var(--skiff-font);}',
      '#skiff-bar[data-mode="insert"]{background:var(--skiff-insert-bg);color:var(--skiff-insert-fg);}',
      '#skiff-bar[data-frost="on"]{backdrop-filter:blur(var(--skiff-blur)) saturate(1.4);',
      '-webkit-backdrop-filter:blur(var(--skiff-blur)) saturate(1.4);}',
    ].join('')
    if (typeof window.__skiff_style === 'function') {
      window.__skiff_style('skiff-status-style', css)
      return
    }
    if (!st) {
      st = document.createElement('style')
      st.id = 'skiff-status-style'
      ;(document.head || document.documentElement).appendChild(st)
    }
    st.textContent = css
  }

  function applyConfig(c) {
    if (!c) return
    for (const k of Object.keys(DEFAULTS)) {
      if (c[k] !== undefined && c[k] !== null) cfg[k] = c[k]
    }
    if (Array.isArray(c.proxyRules)) proxyRules = c.proxyRules
    if (c.browserProxy !== undefined && c.browserProxy !== null) browserProxy = String(c.browserProxy || '')
    if (c.uiLanguage !== undefined && c.uiLanguage !== null) {
      uiLang = c.uiLanguage === 'zh' ? 'zh' : 'en'
      window.__skiff_ui_lang = uiLang
    }
    inject()
    paintProxy()
  }

  // Which proxy applies to `host`? Proxy rules carry the same shape as page profiles: `*`/empty,
  // a host suffix or /regex/. With rules present, no match is DIRECT; without rules a legacy
  // browserProxy setting is the single-proxy fallback.
  function isRegexRule(s) {
    const t = String(s || '').trim()
    return t.length >= 2 && t.startsWith('/') && t.endsWith('/')
  }
  function effectiveProxy(host) {
    const h = String(host || '').toLowerCase()
    const rules = proxyRules.filter((r) => r && Number(r.enabled) !== 0 && String(r.proxy || '').trim())
    if (!rules.length) {
      const p = String(browserProxy || '').trim()
      if (!p || p === 'none' || p === 'off') return null
      return { proxy: p, rule: 'browserProxy', domain: '*' }
    }
    let best = null
    let bestScore = -1
    for (const r of rules) {
      const d = String(r.domain || '').trim()
      let score
      if (!d || d === '*') score = 0
      else if (isRegexRule(d)) {
        try { score = new RegExp(d.slice(1, -1)).test(h) ? 100 : -1 } catch (_) { score = -1 }
      } else {
        const suf = d.replace(/^\./, '').toLowerCase()
        score = h && (h === suf || h.endsWith('.' + suf)) ? 1000 + suf.length : -1
      }
      if (score < 0) continue
      if (score >= bestScore) {
        best = { proxy: String(r.proxy).trim(), rule: r.name || '', domain: d || '*' }
        bestScore = score
      }
    }
    return best
  }
  function proxyTitle(p, host) {
    const lines = [`${t('proxy', '代理')}: ${p.proxy}`, `${t('rule', '规则')}: ${p.rule || '(unnamed)'} · ${p.domain}`]
    if (host) lines.push(`host: ${host}`)
    return lines.join('\n')
  }
  function paintProxy() {
    const set = (el, host) => {
      if (!el) return
      const p = effectiveProxy(host)
      if (!p) {
        el.style.display = 'none'
        el.title = ''
        return
      }
      el.style.display = 'inline-flex'
      el.title = proxyTitle(p, host)
      el.setAttribute('aria-label', `proxy ${p.proxy}`)
    }
    set(proxyEl, location.hostname)
    set(consoleProxyEl, location.hostname)
  }
  const PROXY_ICON = '<svg viewBox="0 0 24 24" width="11" height="11" aria-hidden="true" style="display:block"><path fill="currentColor" d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm6.9 6h-2.7a15.5 15.5 0 0 0-1.4-3.4A8.1 8.1 0 0 1 18.9 8zM12 4c.7 1 1.3 2.4 1.7 4h-3.4C10.7 6.4 11.3 5 12 4zM4.3 14a8.2 8.2 0 0 1 0-4h3.1a16 16 0 0 0 0 4H4.3zm.8 2h2.7c.3 1.2.8 2.3 1.4 3.4A8.1 8.1 0 0 1 5.1 16zm2.7-8H5.1a8.1 8.1 0 0 1 4.1-3.4A15.5 15.5 0 0 0 7.8 8zM12 20c-.7-1-1.3-2.4-1.7-4h3.4c-.4 1.6-1 3-1.7 4zm2.3-6H9.7a14 14 0 0 1 0-4h4.6a14 14 0 0 1 0 4zm.5 5.4c.6-1.1 1.1-2.2 1.4-3.4h2.7a8.1 8.1 0 0 1-4.1 3.4zm1.8-5.4a16 16 0 0 0 0-4h3.1a8.2 8.2 0 0 1 0 4h-3.1z"/></svg>'
  async function loadConfig() {
    const r = await ask('/config')
    if (r && r.config) applyConfig(r.config)
  }

  // ---- the bar -------------------------------------------------------------
  function mount() {
    if (el && el.isConnected) return
    const root = document.createElement('div')
    root.id = 'skiff-bar-root'
    document.documentElement.appendChild(root)

    const b = document.createElement('div')
    b.id = 'skiff-bar'
    const title = document.createElement('span')
    title.id = 'skiff-bar-title'
    title.style.cssText = 'flex:0 1 auto;min-width:0;max-width:40%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;pointer-events:auto'
    const msg = document.createElement('span')
    msg.id = 'skiff-bar-msg'
    msg.style.cssText = 'flex:1 1 auto;min-width:0;text-align:center;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;opacity:0.9'
    const tagsNode = document.createElement('span')
    tagsNode.id = 'skiff-bar-tags'
    tagsNode.style.cssText = 'display:flex;align-items:center;gap:4px;flex:0 0 auto;max-width:30%;overflow:hidden;pointer-events:auto;margin-left:auto'
    const left = document.createElement('span')
    left.id = 'skiff-bar-left'
    left.style.cssText = 'display:flex;align-items:center;gap:4px;flex:0 0 auto;pointer-events:auto'
    const prefixNode = document.createElement('span')
    prefixNode.id = 'skiff-bar-prefix'
    prefixNode.style.cssText = 'display:none;flex:0 0 auto;padding:0 4px;border-radius:2px;font-weight:600;background:var(--skiff-prefix-bg);color:var(--skiff-prefix-fg)'
    const proxy = document.createElement('span')
    proxy.id = 'skiff-bar-proxy'
    proxy.style.cssText = 'display:none;flex:0 0 auto;align-items:center;opacity:0.8;pointer-events:auto;cursor:default'
    proxy.innerHTML = PROXY_ICON
    const scroll = document.createElement('span')
    scroll.id = 'skiff-bar-scroll'
    scroll.style.cssText = 'flex:0 0 auto;min-width:3.2em;text-align:right;opacity:0.8'
    // The transient prefix, proxy icon and scroll percentage form one tight tail group; the
    // bar's 12px flex gap then separates it from the left action cluster so the icon reads as
    // attached to the percentage, not to the buttons.
    const tail = document.createElement('span')
    tail.id = 'skiff-bar-tail'
    tail.style.cssText = 'display:flex;align-items:center;gap:4px;flex:0 0 auto'
    tail.append(prefixNode, proxy, scroll)
    b.append(title, msg, tagsNode, left, tail)
    root.appendChild(b)

    el = root
    bar = b
    titleEl = title
    msgEl = msg
    tagsEl = tagsNode
    leftEl = left
    prefixEl = prefixNode
    proxyEl = proxy
    scrollEl = scroll
    paintProxy()

    b.addEventListener('mouseover', (e) => {
      const t = e.target.closest ? e.target.closest('[data-hint]') : null
      const h = (t && t.dataset.hint) || ''
      if (h === hint) return
      hint = h
      paintMessage()
    })
    b.addEventListener('mouseleave', () => {
      if (!hint) return
      hint = ''
      paintMessage()
    })
    const linkTarget = (e) => (e.target.closest ? e.target.closest('a[href]') : null)
    document.addEventListener('mouseover', (e) => {
      const a = linkTarget(e)
      if (!a || !a.href || a.href.startsWith('javascript:')) return
      if (e.target.closest && e.target.closest('[data-hint]')) return
      if (a.href === link) return
      link = a.href
      paintMessage()
    })
    document.addEventListener('mouseout', (e) => {
      if (!linkTarget(e) || !link) return
      link = ''
      paintMessage()
    })
    window.addEventListener('scroll', scheduleScroll, { passive: true })
    window.addEventListener('resize', scheduleScroll, { passive: true })
    buildControls()
    paint()
  }

  function stateForUi() {
    if (!page) return null
    const plain = (page._plainTags || []).map((t) => t.path)
    const ids = (page._plainTags || []).map((t) => t.id)
    return {
      read: !!page.read,
      pinned: !!page.pinned,
      importance: page.importance || 0,
      urgency: page.urgency || 0,
      aversion: page.aversion || 0,
      tags: plain,
      tagIds: ids,
      leafOnly: !wantsFullPath(cfg.consoleRowTagPath),
      comment: page.comment || '',
    }
  }

  function buildControls() {
    if (!window.SkiffUI) {
      setTimeout(buildControls, 0)
      return
    }
    if (!ui) {
      try {
        ui = window.SkiffUI.mount(leftEl, {
          state: stateForUi,
          onToggleRead: toggleRead,
          onTogglePin: togglePin,
          onRank: (axis, value) => setRank(axis, value == null ? 0 : value),
          onTags: (ids) => setTags(ids),
          onAdd: (anchor) => clickTagPicker(anchor),
          onAddEnter: (anchor) => hoverTagPicker(anchor),
          onAddLeave: () => leaveTagPicker(),
          onComment: (anchor) => openCommentEditor(anchor),
          onCommentEnter: (anchor) => showCommentHover(anchor),
          onCommentLeave: () => leaveCommentHover(),
          onBookmark: () => window.__skiff_reader && window.__skiff_reader("bookmark"),
        }, window.SkiffUI.Controls)
        tagUi = window.SkiffUI.mount(tagsEl, {
          state: stateForUi,
          onTags: (ids) => setTags(ids),
          onAdd: (anchor) => clickTagPicker(anchor),
          onAddEnter: (anchor) => hoverTagPicker(anchor),
          onAddLeave: () => leaveTagPicker(),
        }, window.SkiffUI.TagPill)
      } catch (e) {
        window.__skiff_status_error = String((e && e.stack) || e)
        return
      }
    }
    sig = ''
    paintControls()
  }

  function paint() {
    if (!bar) return
    const on = !!cfg.statusActions && !!page
    bar.dataset.frost = Number(cfg.statusBlur) > 0 ? 'on' : 'off'
    bar.dataset.mode = insertMode ? 'insert' : 'normal'
    bar.style.cssText = on
      ? [
          'position:fixed', 'left:0', 'right:0', 'bottom:0', 'z-index:2147483647',
          'display:flex', 'align-items:center', 'gap:12px',
          'padding:0 8px', 'box-sizing:border-box', 'user-select:none',
          'pointer-events:none', 'white-space:nowrap', 'overflow:hidden',
        ].join(';')
      : [
          'position:fixed', 'right:0', 'bottom:0', 'z-index:2147483647',
          'max-width:70vw', 'border-radius:4px',
          'display:flex', 'align-items:center',
          'padding:0 8px', 'box-sizing:border-box', 'user-select:none',
          'pointer-events:none', 'white-space:nowrap', 'overflow:hidden',
        ].join(';')
    leftEl.style.display = on ? 'flex' : 'none'
    tagsEl.style.display = on ? 'flex' : 'none'
    titleEl.style.maxWidth = on ? '40%' : '60%'
    const title = (page && (page.title || page.url)) || document.title || location.href
    titleEl.textContent = title
    titleEl.dataset.hint = page && page.title && page.url ? page.url : ''
    paintScroll()
    paintPrefix()
    paintMessage()
    paintControls()
    refreshCommentCard()
  }

  // The typed window-instance digit (`1s` = hint into sidecar 1) waiting in the status bar, left of
  // the page progress. The browser pushes it on the digit key and clears it when the prefix is
  // consumed or dropped; the timer clears a digit whose next key never came.
  function paintPrefix() {
    for (const node of [prefixEl, consolePrefixEl]) {
      if (!node) continue
      node.textContent = prefix
      node.style.display = prefix ? '' : 'none'
    }
  }
  function setPrefix(text) {
    prefix = String(text == null ? '' : text)
    if (prefixT) {
      clearTimeout(prefixT)
      prefixT = 0
    }
    if (prefix) {
      const wait = Number(cfg.hintPrefixTimeout) || 3500
      prefixT = setTimeout(() => {
        prefixT = 0
        prefix = ''
        paintPrefix()
        paintConsole()
      }, wait)
    }
    paintPrefix()
    paintConsole()
  }
  window.__skiff_prefix = setPrefix

  function paintMessage() {
    if (msgEl) msgEl.textContent = message || hint || link || ''
    if (consoleMsgEl) {
      consoleMsgEl.textContent = message || ''
      paintConsole()
    }
  }

  // ---- the console's bottom-right status bar ------------------------------------------------
  // The console has no page row and no action cluster: only its transient message and the scroll
  // position of the index's `.tree`. It hugs its content (width:max-content) instead of spanning the
  // bottom edge, and hides when it has nothing to say.
  function paintConsole() {
    if (!consoleBar) return
    consoleBar.dataset.frost = Number(cfg.statusBlur) > 0 ? 'on' : 'off'
    consoleBar.dataset.mode = insertMode ? 'insert' : 'normal'
    const tree = document.querySelector('main.tree')
    let pos = ''
    if (tree) {
      const room = tree.scrollHeight - tree.clientHeight
      if (room > 1) {
        const pct = Math.max(0, Math.min(100, Math.round((tree.scrollTop / room) * 100)))
        pos = pct + '%'
      }
    }
    if (consoleScrollEl) consoleScrollEl.textContent = pos
    paintPrefix()
    paintProxy()
    const text = message || consoleHint || ''
    if (consoleMsgEl) {
      consoleMsgEl.textContent = text
      consoleMsgEl.style.display = text ? '' : 'none'
    }
    consoleBar.style.display = text || pos || prefix || effectiveProxy(location.hostname) ? 'inline-flex' : 'none'
  }

  function mountConsole() {
    if (consoleBar) return
    const root = document.createElement('div')
    root.id = 'skiff-bar-root'
    document.documentElement.appendChild(root)
    const b = document.createElement('div')
    b.id = 'skiff-bar'
    b.style.cssText = [
      'position:fixed', 'right:0', 'bottom:0', 'z-index:2147483647',
      'width:max-content', 'max-width:70vw', 'display:inline-flex', 'align-items:center',
      'gap:8px', 'padding:0 8px', 'box-sizing:border-box', 'user-select:none',
      'pointer-events:none', 'white-space:nowrap', 'overflow:hidden', 'border-radius:4px',
    ].join(';')
    const msg = document.createElement('span')
    msg.id = 'skiff-bar-console-msg'
    msg.style.cssText = 'flex:0 1 auto;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;opacity:0.9'
    const prefixNode = document.createElement('span')
    prefixNode.id = 'skiff-bar-console-prefix'
    prefixNode.style.cssText = 'display:none;flex:0 0 auto;padding:0 4px;border-radius:2px;font-weight:600;background:var(--skiff-prefix-bg);color:var(--skiff-prefix-fg)'
    const proxy = document.createElement('span')
    proxy.id = 'skiff-bar-console-proxy'
    proxy.style.cssText = 'display:none;flex:0 0 auto;align-items:center;opacity:0.8;pointer-events:auto;cursor:default'
    proxy.innerHTML = PROXY_ICON
    const scroll = document.createElement('span')
    scroll.id = 'skiff-bar-console-scroll'
    scroll.style.cssText = 'flex:0 0 auto;opacity:0.8'
    const tail = document.createElement('span')
    tail.id = 'skiff-bar-console-tail'
    tail.style.cssText = 'display:flex;align-items:center;gap:4px;flex:0 0 auto'
    tail.append(prefixNode, proxy, scroll)
    b.append(msg, tail)
    root.appendChild(b)
    consoleBar = b
    consoleMsgEl = msg
    consolePrefixEl = prefixNode
    consoleProxyEl = proxy
    consoleScrollEl = scroll
    const hoverHint = (event) => {
      const node = event.target && event.target.closest ? event.target : null
      const a = node ? node.closest('a[href]') : null
      let h = ''
      if (a && a.href && !a.href.startsWith('javascript:') && a.getAttribute('href') !== '#') {
        // Titles carry their link: the state is already visible on the row itself, so hover says
        // where the link goes.
        h = a.getAttribute('href') || a.href
      } else {
        const target = node ? node.closest('[data-hint]') : null
        h = (target && target.dataset.hint) || ''
      }
      if (h === consoleHint) return
      consoleHint = h
      paintConsole()
    }
    document.addEventListener('mouseover', hoverHint)
    document.addEventListener('mouseout', (event) => {
      if (event.relatedTarget || !consoleHint) return
      consoleHint = ''
      paintConsole()
    })
    document.addEventListener('scroll', scheduleScroll, { passive: true, capture: true })
    window.addEventListener('resize', scheduleScroll, { passive: true })
    setInterval(scheduleScroll, 500)
    paintConsole()
  }

  let scrollQueued = false
  function scheduleScroll() {
    if (scrollQueued) return
    scrollQueued = true
    requestAnimationFrame(() => {
      scrollQueued = false
      paintScroll()
      paintConsole()
    })
  }
  function paintScroll() {
    if (!scrollEl) return
    const doc = document.documentElement
    const room = doc.scrollHeight - window.innerHeight
    if (room <= 0) {
      scrollEl.textContent = ''
      return
    }
    const pct = Math.max(0, Math.min(100, Math.round((window.scrollY / room) * 100)))
    scrollEl.textContent = pct + '%'
  }

  function paintControls() {
    if (!page) {
      if (ui) ui.set(null)
      if (tagUi) tagUi.set(null)
      if (commentCard) closeCommentCard()
      return
    }
    const st = stateForUi()
    const nextSig = [st.read, st.pinned, st.importance, st.urgency, st.aversion, st.tagIds.join(','), st.leafOnly, st.comment].join('|')
    if (nextSig === sig) return
    sig = nextSig
    if (ui) ui.set(st)
    if (tagUi) tagUi.set(st)
  }

  // ---- page state ----------------------------------------------------------
  function plainTags(raw) {
    // Plain tags only: a root names a tree, a rank or rank-axis names an axis; neither is a page tag.
    return (raw || []).filter((t) => t && !t.root && t.rank == null && t.rank_axis == null)
  }

  async function refreshPage() {
    if (!pageId) return
    const r = await ask('/page_get', { page_id: pageId })
    if (!r || r.ok === false || !r.page) return
    page = r.page
    tags = plainTags(r.tags)
    page._plainTags = tags
    page.tag_ids = tags.map((t) => t.id)
    paint()
  }

  let refreshT = 0
  function scheduleRefresh() {
    if (refreshT) return
    refreshT = setTimeout(() => {
      refreshT = 0
      refreshPage()
    }, 30)
  }

  window.__skiff_page_delta = (delta) => {
    if (!pageId || !delta) return
    if ((delta.gone || []).includes(pageId)) {
      page = null
      paint()
      return
    }
    const row = (delta.pages || []).find((p) => p.id === pageId)
    if (!row) return
    const curIds = (page._plainTags || []).map((t) => t.id).join(',')
    const rowIds = (row.tag_ids || []).join(',')
    page = { ...page, ...row }
    if (curIds !== rowIds) scheduleRefresh()
    paint()
  }

  // ---- writes --------------------------------------------------------------
  async function toggleRead() {
    if (!page) return
    const next = page.read ? 'unread' : 'read'
    page.read = next === 'read'
    paint()
    const r = await ask('/set_state', { page_id: pageId, state: next })
    if (!r || r.ok === false) {
      page.read = !page.read
      paint()
    }
  }

  async function togglePin() {
    if (!page) return
    const next = !page.pinned
    page.pinned = next
    paint()
    const r = await ask('/set_pin', { page_id: pageId, pinned: next })
    if (!r || r.ok === false) {
      page.pinned = !page.pinned
      paint()
    }
  }

  async function setRank(axis, value) {
    if (!page) return
    const old = page[axis] || 0
    page[axis] = value
    paint()
    const r = await ask('/set_rank', { page_id: pageId, axis, value })
    if (!r || r.ok === false) {
      page[axis] = old
      paint()
    }
  }

  async function setTags(ids) {
    if (!page) return
    const r = await ask('/set_tags', { page_id: pageId, tag_ids: ids })
    if (!r || r.ok === false) return
    if (page && page._plainTags) {
      page._plainTags = page._plainTags.filter((t) => ids.includes(t.id))
      page.tag_ids = page._plainTags.map((t) => t.id)
      tags = page._plainTags.map((t) => t.path)
      paint()
    }
    scheduleRefresh()
    if (picker) picker.setChosen(new Set(page._plainTags.map((t) => t.id)))
  }

  // ---- comment card --------------------------------------------------------
  // The status bar's comment button: hovering shows the page's note in a floating card, clicking
  // opens the editor in that same card. The note lives in the store (`/set_comment`), so it stays
  // with the page and travels in `/page_get`, `/ctx_pages` and delta rows.
  function cancelCommentHide() {
    if (commentHideT) { clearTimeout(commentHideT); commentHideT = 0 }
  }
  function closeCommentCard() {
    cancelCommentHide()
    commentHover = false
    commentEditing = false
    commentSaving = false
    if (commentCard) { commentCard.remove(); commentCard = null }
    commentAnchor = null
  }
  function scheduleCommentHide() {
    cancelCommentHide()
    if (commentEditing) return
    commentHideT = setTimeout(() => {
      commentHideT = 0
      if (!commentHover && !commentEditing) closeCommentCard()
    }, 180)
  }
  function ensureCommentCard() {
    if (commentCard) return commentCard
    const card = document.createElement('div')
    card.className = 'skiff-ui comment-card'
    card.addEventListener('mouseenter', () => { commentHover = true; cancelCommentHide() })
    card.addEventListener('mouseleave', () => {
      commentHover = false
      if (!commentEditing) scheduleCommentHide()
    })
    card.addEventListener('mousedown', (e) => e.stopPropagation())
    document.documentElement.appendChild(card)
    commentCard = card
    return card
  }
  function placeCommentCard(anchor) {
    if (!commentCard || !anchor) return
    const r = anchor.getBoundingClientRect()
    const w = commentCard.offsetWidth || 240
    const h = commentCard.offsetHeight || 44
    const left = Math.max(4, Math.min(r.left, window.innerWidth - w - 4))
    let top = r.top - h - 6
    if (top < 4) top = Math.min(window.innerHeight - h - 4, r.bottom + 6)
    commentCard.style.left = left + 'px'
    commentCard.style.top = Math.max(4, top) + 'px'
  }
  function renderCommentRead(anchor) {
    if (!page) return
    const card = ensureCommentCard()
    commentEditing = false
    const text = String(page.comment || '')
    card.replaceChildren()
    const body = document.createElement('div')
    body.className = text ? 'comment-text' : 'comment-empty'
    body.textContent = text || t('No comments yet — click to add', '还没有评论 — 点击添加')
    body.addEventListener('click', () => openCommentEditor(anchor))
    card.appendChild(body)
    if (text) {
      const foot = document.createElement('div')
      foot.className = 'comment-foot'
      foot.textContent = t('click to edit', '点击编辑')
      card.appendChild(foot)
    }
    card.style.display = 'block'
    placeCommentCard(anchor)
  }
  function openCommentEditor(anchor) {
    if (!page) return
    if (anchor) commentAnchor = anchor
    if (!commentAnchor) return
    commentHover = true
    commentEditing = true
    cancelCommentHide()
    const card = ensureCommentCard()
    card.replaceChildren()
    const input = document.createElement('textarea')
    input.className = 'comment-input'
    input.placeholder = t('write a comment…', '写评论…')
    input.value = page.comment || ''
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        input.blur()
        closeCommentCard()
      } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault()
        e.stopPropagation()
        void saveComment(input.value)
      }
    })
    const actions = document.createElement('div')
    actions.className = 'comment-actions'
    const cancel = document.createElement('button')
    cancel.type = 'button'
    cancel.textContent = t('Cancel', '取消')
    cancel.addEventListener('click', (e) => {
      e.preventDefault()
      e.stopPropagation()
      input.blur()
      closeCommentCard()
    })
    const save = document.createElement('button')
    save.type = 'button'
    save.className = 'save'
    save.textContent = t('Save', '保存')
    save.addEventListener('click', (e) => {
      e.preventDefault()
      e.stopPropagation()
      void saveComment(input.value)
    })
    actions.append(cancel, save)
    card.append(input, actions)
    card.style.display = 'block'
    placeCommentCard(commentAnchor)
    setTimeout(() => {
      try {
        input.focus()
        input.setSelectionRange(input.value.length, input.value.length)
      } catch { /* focus is enough */ }
    }, 0)
  }
  async function saveComment(text) {
    if (!page || commentSaving) return
    const id = pageId
    commentSaving = true
    const r = await ask('/set_comment', { page_id: id, comment: text })
    commentSaving = false
    if (!r || r.ok === false) {
      flashMessage(r && r.err ? `${t('comment save failed', '评论保存失败')}: ${r.err}` : t('comment save failed', '评论保存失败'))
      return
    }
    if (page && pageId === id) {
      page.comment = typeof r.comment === 'string' ? r.comment : String(text || '').trim()
      paint()
    }
    closeCommentCard()
  }
  function showCommentHover(anchor) {
    if (!page || commentEditing) return
    commentAnchor = anchor
    commentHover = true
    cancelCommentHide()
    renderCommentRead(anchor)
  }
  function leaveCommentHover() {
    commentHover = false
    if (!commentEditing) scheduleCommentHide()
  }
  function refreshCommentCard() {
    if (!commentCard || commentEditing || !commentAnchor) return
    if (commentHover) renderCommentRead(commentAnchor)
  }

  let tagHover = false
  function hoverTagPicker(anchor) {
    tagHover = true
    if (picker) picker.keep()
    else openTagPicker(anchor, { fromHover: true })
  }
  function clickTagPicker(anchor) {
    tagHover = true
    if (picker) picker.keep()
    else openTagPicker(anchor, {})
  }
  function leaveTagPicker() {
    tagHover = false
    if (picker) picker.leave()
  }
  async function openTagPicker(anchor, opts = {}) {
    if (picker) return
    const forest = await ask('/forest')
    if (!forest || forest.ok === false || !Array.isArray(forest.forest)) return
    if (opts.fromHover && !tagHover) return
    if (picker) return
    // The picker is the console's one-level cascade: roots are containers (click opens their
    // level), plain tags are picks, and rank/rank-axis nodes are neither. Roots keep their path as
    // the level key so the hover trail is just the tag path.
    const rows = []
    const walk = (nodes, prefix) => {
      for (const n of nodes || []) {
        const path = prefix ? `${prefix}::${n.name}` : n.name
        const plain = n.rank == null && n.rank_axis == null
        if (!prefix) {
          if (plain) rows.push({ id: n.id, name: n.name, path, pick: false })
        } else if (!n.root && plain) {
          rows.push({ id: n.id, name: n.name, path, pick: true })
        }
        if (n.children && n.children.length) walk(n.children, path)
      }
    }
    walk(forest.forest, '')
    const chosen = new Set((page && page._plainTags ? page._plainTags : []).map((t) => t.id))
    picker = window.SkiffUI.openPicker(anchor, {
      rows,
      chosen,
      onToggle: async (id) => {
        if (!page) return
        const cur = (page._plainTags || []).map((t) => t.id)
        const ids = cur.includes(id) ? cur.filter((x) => x !== id) : [...cur, id]
        await setTags(ids)
        if (picker) picker.setChosen(new Set((page._plainTags || []).map((t) => t.id)))
      },
      onClose: () => {
        picker = null
        tagHover = false
      },
    })
    if (!tagHover) picker.leave()
  }

  // ---- boot ----------------------------------------------------------------
  window.__skiff_statusbar_poke = async () => {
    await loadConfig()
    if (consoleBar) paintConsole()
    else if (page) await refreshPage()
    else paint()
  }

  async function boot() {
    if (location.protocol === 'skiff:' && location.host === 'panel') {
      await loadConfig()
      const start = () => { mountConsole(); paintConsole() }
      if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true })
      else start()
      return
    }
    await loadConfig()
    for (let i = 0; i < 25; i++) {
      const self = await ask('/page_self')
      if (self && self.ok && self.page_id) {
        pageId = self.page_id
        break
      }
      await new Promise((r) => setTimeout(r, 150))
    }
    if (!pageId) return
    const r = await ask('/page_get', { page_id: pageId })
    if (!r || r.ok === false || !r.page) return
    page = r.page
    tags = plainTags(r.tags)
    page._plainTags = tags
    page.tag_ids = tags.map((t) => t.id)
    mount()
  }

  window.__skiff_statusbar = true
  boot()
})()
