// Markdown backend for the reader page (ADR-0012).
//
// A markdown document is served like EPUB/PDF: the page row's url is the file address, the tab loads
// `skiff://reader/?doc=<id>`, and `/doc/<id>/file` serves the text. Rendering happens in this shell
// (not in the document page), so the reader keys, status bar, progress, bookmarks, find and hints are
// the same as an ebook's. The parser is the exporter's own shapes, so an export round-trips into what
// the page looked like. Headings become the outline: `t` lists them, `[`/`]` step between them, a
// bookmark is nested by heading level, and the reading position is `md:<heading>:<fraction>`.

// Reader format presets. Theme = palette; style = typography/spacing. `anthropic` is the default
// warm-beige eye-care look; the gruvbox pair matches the terminal, flexoki the desktop alternate.
// The Rust side (`skiffd::rules::PROFILE_THEMES` / `PROFILE_STYLES`) validates the same names.
const MD_THEMES = {
  anthropic: {
    label: 'Anthropic beige',
    bg: '#f4f0e6', fg: '#1f1e1d', muted: '#5f5b53',
    rule: 'rgba(31,30,29,0.16)', code: 'rgba(31,30,29,0.085)', accent: '#a94c2b',
  },
  'gruvbox-light': {
    label: 'Gruvbox Light',
    bg: '#fbf1c7', fg: '#3c3836', muted: '#7c6f64',
    rule: 'rgba(60,56,54,0.18)', code: 'rgba(60,56,54,0.09)', accent: '#b57614',
  },
  'gruvbox-dark': {
    label: 'Gruvbox Dark',
    bg: '#282828', fg: '#ebdbb2', muted: '#a89984',
    rule: 'rgba(235,219,178,0.18)', code: 'rgba(235,219,178,0.10)', accent: '#fabd2f',
  },
  'flexoki-light': {
    label: 'Flexoki Light',
    bg: '#fffcf0', fg: '#100f0f', muted: '#6f6e69',
    rule: 'rgba(16,15,15,0.18)', code: '#f2f0e5', accent: '#bc5215',
  },
  'github-light': {
    label: 'GitHub Light',
    bg: '#ffffff', fg: '#1f2328', muted: '#656d76',
    rule: '#d0d7de', code: '#f6f8fa', accent: '#0969da',
  },
  'solarized-light': {
    label: 'Solarized Light',
    bg: '#fdf6e3', fg: '#586e75', muted: '#839496',
    rule: '#eee8d5', code: '#eee8d5', accent: '#268bd2',
  },
  'tokyo-night': {
    label: 'Tokyo Night',
    bg: '#1a1b26', fg: '#c0caf5', muted: '#9aa5ce',
    rule: 'rgba(192,202,245,0.18)', code: '#24283b', accent: '#7aa2f7',
  },
  dracula: {
    label: 'Dracula',
    bg: '#282a36', fg: '#f8f8f2', muted: '#a7b0ce',
    rule: 'rgba(248,248,242,0.16)', code: '#44475a', accent: '#ff79c6',
  },
}

const MD_STYLES = {
  web: { label: 'Web' },
  serif: { label: 'Serif' },
  compact: { label: 'Compact' },
  mono: { label: 'Mono' },
}

const isRegexRule = (s) => {
  const t = String(s || '').trim()
  return t.length >= 2 && t.startsWith('/') && t.endsWith('/')
}

export async function bootMd(ctx) {
  const { docId, meta, pageId, progressPageId, saved, root, setStatus, ask, config } = ctx
  const zh = (config && config.uiLanguage) === 'zh'
  const t = (en, label) => (zh ? label : en)
  const profileRuleSummary = (p) => {
    if (!p) return t('default (built-in)', '默认（内置）')
    const parts = [(p.domain || '*').trim() || '*']
    if (p.selector) parts.push(`${t('sel', '选择器')} ${p.selector}`)
    if (p.text) parts.push(`${t('txt', '文本')} ${p.text}`)
    return `${p.name} · ${parts.join(' · ')}`
  }

  let bookTitle = meta.title || ''
  let baseFontSize = Math.min(32, Math.max(10, Number(config && config.fontSize) || 16))
  let zoom = Math.min(4, Math.max(0.25, Number(config && config.zoom) || 1))
  let outline = []
  let mdSource = ''
  let mdBody = ''
  let saveTimer = 0
  let scrollScheduled = false
  let lastSaved = ''
  let activeProfile = null
  let mdFormat = { theme: 'anthropic', style: 'web', font_size: 0, margin: 0 }
  const docBase = String(meta.url || location.href).split('#')[0]

  // ------------------------------ format / profiles ------------------------------

  const hostOf = (url) => {
    try {
      return new URL(String(url || ''), docBase).hostname.toLowerCase()
    } catch (_) {
      return ''
    }
  }

  const ruleText = (text, hay) => {
    const t = String(text || '')
    if (!t) return true
    if (isRegexRule(t)) {
      try {
        return new RegExp(t.slice(1, -1)).test(hay)
      } catch (_) {
        return false
      }
    }
    return String(hay).includes(t)
  }

  const domainScore = (domain, host) => {
    const d = String(domain || '').trim()
    if (!d || d === '*') return 0
    if (isRegexRule(d)) {
      try {
        return new RegExp(d.slice(1, -1)).test(host) ? 100 : -1
      } catch (_) {
        return -1
      }
    }
    const suffix = d.replace(/^\./, '').toLowerCase()
    if (!host) return -1
    return host === suffix || host.endsWith('.' + suffix) ? 1000 + suffix.length : -1
  }

  const profileMatches = (p, host, article) => {
    const score = domainScore(p.domain, host)
    if (score < 0) return -1
    const hasSelector = String(p.selector || '').trim() !== ''
    const hasText = String(p.text || '') !== ''
    if (hasSelector) {
      let node = null
      try {
        node = article.matches(p.selector) ? article : article.querySelector(p.selector)
      } catch (_) {
        return -1
      }
      if (!node) return -1
      if (hasText && !ruleText(p.text, node.textContent || '')) return -1
    } else if (hasText && !ruleText(p.text, article.textContent || '')) return -1
    return score
  }

  function applyMdFormat(themeId, styleId, fontSize, marginPx) {
    const theme = MD_THEMES[themeId] || MD_THEMES.anthropic
    const chosenTheme = MD_THEMES[themeId] ? themeId : 'anthropic'
    const style = MD_STYLES[styleId] ? styleId : 'web'
    const size = Number(fontSize) > 0 && Number.isFinite(Number(fontSize))
      ? Number(fontSize)
      : Math.min(32, Math.max(10, Number(config && config.fontSize) || 16))
    baseFontSize = Math.min(48, Math.max(10, size))
    document.documentElement.dataset.reader = 'md'
    document.documentElement.dataset.mdTheme = chosenTheme
    document.documentElement.dataset.mdStyle = style
    const s = document.documentElement.style
    s.setProperty('--md-bg', theme.bg)
    s.setProperty('--md-fg', theme.fg)
    s.setProperty('--md-muted', theme.muted)
    s.setProperty('--md-rule', theme.rule)
    s.setProperty('--md-code', theme.code)
    s.setProperty('--md-accent', theme.accent)
    const margin = Number(marginPx) > 0 && Number.isFinite(Number(marginPx))
      ? Math.round(Math.min(480, Math.max(0, Number(marginPx))))
      : 0
    if (margin > 0) s.setProperty('--md-margin-x', margin + 'px')
    else s.removeProperty('--md-margin-x')
    applyFont()
  }

  // Apply the default immediately so the document never flashes the old card/white palette.
  applyMdFormat('anthropic', 'web', 0, 0)

  const safeDecode = (text) => {
    try {
      return decodeURIComponent(text)
    } catch (_) {
      return text
    }
  }

  const resolveUrl = (raw, base) => {
    const s = String(raw || '').trim()
    if (!s) return ''
    if (/^(?:javascript|vbscript):/i.test(s)) return ''
    if (/^(?:data|blob):|^#/i.test(s)) return s
    try {
      return new URL(s, base).href
    } catch (_) {
      return s
    }
  }

  const mdHtmlEsc = (s) =>
    String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

  // Inline. Code spans are lifted out first: whatever they hold is text, not markup.
  function mdInlineHtml(text) {
    const codes = []
    let s = String(text).replace(/`([^`]+)`/g, (_m, code) => {
      codes.push(`<code>${mdHtmlEsc(code)}</code>`)
      return `\u0000${codes.length - 1}\u0000`
    })
    s = mdHtmlEsc(s)
    s = s.replace(/!\[([^\]]*)\]\(([^)\s]+)\)/g, (_m, alt, src) => `<img alt="${alt}" src="${src}">`)
    s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, label, href) => `<a href="${href}">${label}</a>`)
    s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    s = s.replace(/(^|[\s(])\*([^*\s][^*]*)\*/g, '$1<em>$2</em>')
    s = s.replace(/~~([^~]+)~~/g, '<s>$1</s>')
    s = s.replace(/&lt;(https?:[^&\s]+)&gt;/g, '<a href="$1">$1</a>')
    return s.replace(/\u0000(\d+)\u0000/g, (_m, i) => codes[Number(i)])
  }

  // Blocks. The shapes are the ones the exporter writes, so a file round-trips into what the page
  // looked like: headings, fences, quotes, lists, GFM tables, rules, paragraphs.
  function mdBodyHtml(text) {
    const lines = String(text).replace(/\r\n?/g, '\n').split('\n')
    const html = []
    let para = []
    // A list is a stack of open shapes, one per indent: an item that goes deeper opens a child list
    // inside the item above it, and an item that comes back out closes them level by level. Flat was
    // not enough — the exporter writes nested lists, and a reader that flattens them changes what
    // the page said.
    let stack = [] // [{ indent, tag, items: [{ html, kids: [list] }] }]
    let fence = null // { lang, body }
    const closePara = () => {
      if (para.length) {
        html.push(`<p>${mdInlineHtml(para.join(' '))}</p>`)
        para = []
      }
    }
    const listHtml = (l) =>
      `<${l.tag}>${l.items.map((it) => `<li>${it.html}${it.kids.map(listHtml).join('')}</li>`).join('')}</${l.tag}>`
    const closeList = () => {
      while (stack.length) {
        const done = stack.pop()
        if (stack.length) {
          const parent = stack[stack.length - 1]
          parent.items[parent.items.length - 1].kids.push(done)
        } else {
          html.push(listHtml(done))
        }
      }
    }
    const closeTo = (indent) => {
      while (stack.length && stack[stack.length - 1].indent > indent) {
        const done = stack.pop()
        const parent = stack[stack.length - 1]
        parent.items[parent.items.length - 1].kids.push(done)
      }
    }
    const cells = (row) =>
      row.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim())
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i]
      if (fence) {
        if (/^```\s*$/.test(line)) {
          const lang = fence.lang.replace(/[^A-Za-z0-9_+.#-]/g, '')
          const cls = lang ? ` class="language-${lang}"` : ''
          html.push(`<pre><code${cls}>${mdHtmlEsc(fence.body.join('\n'))}</code></pre>`)
          fence = null
        } else {
          fence.body.push(line)
        }
        continue
      }
      const open = line.match(/^```(\S*)\s*$/)
      if (open) {
        closePara()
        closeList()
        fence = { lang: open[1], body: [] }
        continue
      }
      if (!line.trim()) {
        closePara()
        closeList()
        continue
      }
      const head = line.match(/^(#{1,6})\s+(.*)$/)
      if (head) {
        closePara()
        closeList()
        const l = head[1].length
        html.push(`<h${l}>${mdInlineHtml(head[2])}</h${l}>`)
        continue
      }
      if (/^\s*([-*_])\1{2,}\s*$/.test(line)) {
        closePara()
        closeList()
        html.push('<hr>')
        continue
      }
      const item = line.match(/^(\s*)([-*+]|\d+\.)\s+(.*)$/)
      if (item) {
        closePara()
        const indent = item[1].length
        const tag = /\d/.test(item[2]) ? 'ol' : 'ul'
        closeTo(indent)
        const top = stack[stack.length - 1]
        // Same level and same shape: one more item. A different shape at the same level, or a
        // level that is not open yet, starts a list — the child of the item above when there is
        // one, so `  - a rung` lands inside the rung it belongs to.
        if (top && top.indent === indent && top.tag === tag) {
          top.items.push({ html: mdInlineHtml(item[3]), kids: [] })
        } else {
          if (top && top.indent === indent) {
            const done = stack.pop()
            if (stack.length) {
              const parent = stack[stack.length - 1]
              parent.items[parent.items.length - 1].kids.push(done)
            } else {
              html.push(listHtml(done))
            }
          }
          stack.push({ indent, tag, items: [{ html: mdInlineHtml(item[3]), kids: [] }] })
        }
        continue
      }
      const quote = line.match(/^>\s?(.*)$/)
      if (quote) {
        closePara()
        closeList()
        const body = [quote[1]]
        while (i + 1 < lines.length && /^>/.test(lines[i + 1])) body.push(lines[++i].replace(/^>\s?/, ''))
        html.push(`<blockquote>${mdBodyHtml(body.join('\n'))}</blockquote>`)
        continue
      }
      if (/^\s*\|/.test(line) && i + 1 < lines.length && /^\s*\|[\s:|-]+\|\s*$/.test(lines[i + 1])) {
        closePara()
        closeList()
        const th = cells(line).map((c) => `<th>${mdInlineHtml(c)}</th>`).join('')
        i += 1
        const rows = []
        while (i + 1 < lines.length && /^\s*\|/.test(lines[i + 1])) {
          rows.push(cells(lines[++i]).map((c) => `<td>${mdInlineHtml(c)}</td>`).join(''))
        }
        html.push(`<table><thead><tr>${th}</tr></thead><tbody>${rows.map((r) => `<tr>${r}</tr>`).join('')}</tbody></table>`)
        continue
      }
      para.push(line.trim())
    }
    if (fence) html.push(`<pre><code>${mdHtmlEsc(fence.body.join('\n'))}</code></pre>`)
    closePara()
    closeList()
    return html.join('\n')
  }

  // The head the exporter writes: `---`, `key: value`, `---`. `title` names the page and `url` is
  // where `M` goes back to; the body never repeats the link.
  function mdFrontmatter(text) {
    const m = String(text).match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n?/)
    if (!m) return { meta: {}, body: text }
    const fm = {}
    for (const line of m[1].split(/\r?\n/)) {
      const kv = line.match(/^([A-Za-z_][\w-]*):\s*(.*)$/)
      if (!kv) continue
      fm[kv[1].toLowerCase()] = kv[2].trim().replace(/^"(.*)"$/, '$1')
    }
    return { meta: fm, body: String(text).slice(m[0].length) }
  }

  // ------------------------------ load ------------------------------

  setStatus('opening…')
  let raw = ''
  try {
    const res = await fetch(`/doc/${docId}/file`)
    if (!res.ok) throw new Error(`document request answered HTTP ${res.status}`)
    raw = await res.text()
  } catch (e) {
    setStatus('cannot read document: ' + (e && e.message ? e.message : e), true)
    return
  }
  const { meta: fm, body } = mdFrontmatter(raw)
  mdBody = body
  if (fm.title) {
    bookTitle = fm.title
    document.title = fm.title
  }
  mdSource = fm.url ? resolveUrl(fm.url, docBase) : ''

  // ------------------------------ render ------------------------------

  const article = document.createElement('article')
  article.className = 'md-doc'
  article.innerHTML = mdBodyHtml(body)
  root.appendChild(article)

  // Links and images in a document are relative to the document, not to the reader shell's
  // `skiff://reader/` address; rewrite them so the browser resolves them against the real source.
  for (const a of article.querySelectorAll('a[href]')) {
    const rawHref = a.getAttribute('href') || ''
    if (/^(?:javascript|vbscript):/i.test(rawHref)) {
      a.removeAttribute('href')
      continue
    }
    if (rawHref.startsWith('#')) {
      a.addEventListener('click', (e) => {
        e.preventDefault()
        scrollToAnchor(rawHref.slice(1))
      })
      continue
    }
    const abs = resolveUrl(rawHref, docBase)
    if (abs) a.setAttribute('href', abs)
  }
  for (const img of article.querySelectorAll('img[src]')) {
    const rawSrc = (img.getAttribute('src') || '').trim()
    if (!rawSrc || /^(?:data|blob):/i.test(rawSrc)) continue
    if (/^[A-Za-z][A-Za-z0-9+.-]*:/.test(rawSrc) || rawSrc.startsWith('//')) {
      const abs = resolveUrl(rawSrc, docBase)
      if (abs) img.setAttribute('src', abs)
      continue
    }
    // A relative image in a local document goes through the reader shell: Chromium refuses
    // `file:` subresources from a custom scheme, and the shell's asset route keeps the read inside
    // the document's directory.
    if ((/^file:/i.test(docBase) || meta.local === true) && !rawSrc.startsWith('/')) {
      const pathPart = rawSrc.split(/[?#]/)[0]
      const encoded = pathPart.split('/').map((seg) => encodeURIComponent(seg)).join('/')
      img.setAttribute('src', `/doc/${docId}/asset/${encoded}`)
      continue
    }
    const abs = resolveUrl(rawSrc, docBase)
    if (abs) img.setAttribute('src', abs)
  }

  // ------------------------------ profiles + format menu ------------------------------

  let whoEl = null
  let menuTheme = null
  let menuStyle = null
  let menuSize = null
  let menuMargin = null

  const syncMenu = () => {
    if (whoEl) whoEl.textContent = activeProfile ? `${t('profile', '配置')}: ${profileRuleSummary(activeProfile)}` : t('default (built-in)', '默认（内置）')
    if (menuTheme) menuTheme.value = mdFormat.theme
    if (menuStyle) menuStyle.value = mdFormat.style
    if (menuSize) menuSize.value = mdFormat.font_size ? String(mdFormat.font_size) : ''
    if (menuMargin) menuMargin.value = mdFormat.margin ? String(mdFormat.margin) : ''
  }

  const saveActiveProfile = async () => {
    const source = activeProfile
      ? {
          name: activeProfile.name,
          domain: activeProfile.domain || '',
          selector: activeProfile.selector || '',
          text: activeProfile.text || '',
        }
      : { name: 'default', domain: '*', selector: '', text: '' }
    const body = {
      ...source,
      theme: mdFormat.theme,
      style: mdFormat.style,
      font_size: mdFormat.font_size || 0,
      margin: mdFormat.margin || 0,
      generate_md: activeProfile ? activeProfile.generate_md || 0 : 0,
    }
    const answer = await ask('/profile_set', body).catch(() => null)
    if (answer && answer.ok) {
      activeProfile = { ...(activeProfile || {}), ...body, id: answer.id, enabled: 1, updated_at: Date.now() }
      syncMenu()
    } else if (window.__skiff_message) {
      window.__skiff_message('profile save failed: ' + ((answer && answer.err) || 'no channel'))
    }
  }

  const changeFormat = (patch) => {
    mdFormat = { ...mdFormat, ...patch }
    applyMdFormat(mdFormat.theme, mdFormat.style, mdFormat.font_size, mdFormat.margin)
    saveActiveProfile()
  }

  const buildMenu = () => {
    if (document.querySelector('.md-fab')) return
    const fab = document.createElement('div')
    fab.className = 'md-fab'
    const btn = document.createElement('button')
    btn.type = 'button'
    btn.className = 'md-fab-btn'
    btn.title = t('reading format', '阅读格式')
    btn.setAttribute('aria-label', t('reading format', '阅读格式'))
    btn.innerHTML =
      '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M19.14 12.94a7.43 7.43 0 0 0 .05-1.88l2.03-1.58a.5.5 0 0 0 .12-.64l-1.92-3.32a.5.5 0 0 0-.6-.22l-2.39.96a7.3 7.3 0 0 0-1.63-.94l-.36-2.54A.5.5 0 0 0 13.44 2h-3.84a.5.5 0 0 0-.5.42l-.36 2.54c-.58.24-1.12.56-1.63.94l-2.39-.96a.5.5 0 0 0-.6.22L2.2 8.48a.5.5 0 0 0 .12.64l2.03 1.58a7.43 7.43 0 0 0 0 1.88L2.32 14.16a.5.5 0 0 0-.12.64l1.92 3.32c.13.23.4.32.65.21l2.39-.96c.5.38 1.05.7 1.63.94l.36 2.54a.5.5 0 0 0 .5.42h3.84a.5.5 0 0 0 .5-.42l.36-2.54a7.3 7.3 0 0 0 1.63-.94l2.39.96c.25.11.52.02.65-.21l1.92-3.32a.5.5 0 0 0-.12-.64l-2.03-1.62zM12 15.5A3.5 3.5 0 1 1 12 8.5a3.5 3.5 0 0 1 0 7z"/></svg>'
    const panel = document.createElement('div')
    panel.className = 'md-fab-menu'
    const title = document.createElement('div')
    title.className = 'md-fab-title'
    title.textContent = t('reading format', '阅读格式')
    whoEl = document.createElement('div')
    whoEl.className = 'md-fab-who'
    const makeSelect = (options, current, onChange) => {
      const sel = document.createElement('select')
      sel.className = 'md-fab-in'
      for (const [id, label] of options) {
        const opt = document.createElement('option')
        opt.value = id
        opt.textContent = label
        sel.appendChild(opt)
      }
      sel.value = current
      sel.addEventListener('change', () => onChange(sel.value))
      return sel
    }
    const row = (label, control) => {
      const r = document.createElement('label')
      r.className = 'md-fab-row'
      const span = document.createElement('span')
      span.textContent = label
      r.append(span, control)
      return r
    }
    menuTheme = makeSelect(
      Object.entries(MD_THEMES).map(([id, t]) => [id, t.label]),
      mdFormat.theme,
      (v) => changeFormat({ theme: v }),
    )
    menuStyle = makeSelect(
      Object.entries(MD_STYLES).map(([id, s]) => [id, zh ? t(s.label, ({ Web: '网页', Serif: '衬线', Compact: '紧凑', Mono: '等宽' })[s.label] || s.label) : s.label]),
      mdFormat.style,
      (v) => changeFormat({ style: v }),
    )
    menuSize = document.createElement('input')
    menuSize.className = 'md-fab-in md-fab-size'
    menuSize.type = 'number'
    menuSize.min = '10'
    menuSize.max = '48'
    menuSize.step = '1'
    menuSize.placeholder = 'inherit'
    menuSize.addEventListener('change', () => {
      const raw = menuSize.value.trim()
      const n = raw === '' ? 0 : Number(raw)
      if (!Number.isFinite(n)) {
        syncMenu()
        return
      }
      const size = n <= 0 ? 0 : Math.round(Math.min(48, Math.max(10, n)))
      menuSize.value = size ? String(size) : ''
      changeFormat({ font_size: size })
    })
    menuMargin = document.createElement('input')
    menuMargin.className = 'md-fab-in md-fab-size'
    menuMargin.type = 'number'
    menuMargin.min = '0'
    menuMargin.max = '480'
    menuMargin.step = '1'
    menuMargin.placeholder = 'auto'
    menuMargin.addEventListener('change', () => {
      const raw = menuMargin.value.trim()
      const n = raw === '' ? 0 : Number(raw)
      if (!Number.isFinite(n)) {
        syncMenu()
        return
      }
      const margin = n <= 0 ? 0 : Math.round(Math.min(480, Math.max(0, n)))
      menuMargin.value = margin ? String(margin) : ''
      changeFormat({ margin })
    })
    panel.append(title, whoEl, row(t('theme', '主题'), menuTheme), row(t('style', '风格'), menuStyle), row(t('size px', '字号 px'), menuSize), row(t('margin px', '边距 px'), menuMargin))
    fab.append(btn, panel)
    document.body.appendChild(fab)
    syncMenu()
  }

  try {
    const ans = await ask('/profile_list').catch(() => null)
    const rows = Array.isArray(ans && ans.profiles) ? ans.profiles : []
    const host = hostOf(mdSource || docBase) || hostOf(location.href)
    let best = null
    let bestScore = -1
    for (const p of rows) {
      if (Number(p.enabled) !== 1) continue
      const score = profileMatches(p, host, article)
      if (score >= 0 && score >= bestScore) {
        best = p
        bestScore = score
      }
    }
    activeProfile = best
    mdFormat = {
      theme: best && MD_THEMES[best.theme] ? best.theme : 'anthropic',
      style: best && MD_STYLES[best.style] ? best.style : 'web',
      font_size: best && Number(best.font_size) > 0 ? Number(best.font_size) : 0,
      margin: best && Number(best.margin) > 0 ? Number(best.margin) : 0,
    }
    applyMdFormat(mdFormat.theme, mdFormat.style, mdFormat.font_size, mdFormat.margin)
  } catch (_) {}
  buildMenu()

  const absTop = (el) => el.getBoundingClientRect().top + window.scrollY

  const slugify = (text) => {
    const base =
      String(text || '')
        .trim()
        .toLowerCase()
        .replace(/[^\p{L}\p{N}\s-]/gu, '')
        .replace(/\s+/g, '-')
        .replace(/-+/g, '-')
        .replace(/^-|-$/g, '') || 'section'
    let slug = base
    let n = 1
    while (document.getElementById(slug)) slug = `${base}-${++n}`
    return slug
  }

  // Headings are the outline: `t` lists them, `[`/`]` step between them, a bookmark nests by level.
  const stack = [] // open heading levels [{ level, title }]
  for (const el of article.querySelectorAll('h1,h2,h3,h4,h5,h6')) {
    const level = Number(el.tagName.slice(1)) || 1
    const title = (el.textContent || '').trim() || `Section ${outline.length + 1}`
    if (!el.id) el.id = slugify(title)
    while (stack.length && stack[stack.length - 1].level >= level) stack.pop()
    const path = stack.map((s) => s.title).concat(title)
    stack.push({ level, title })
    outline.push({ title, level, path, index: outline.length, el })
  }

  function scrollToAnchor(fragment) {
    const id = safeDecode(fragment)
    const el = document.getElementById(id)
    if (el) window.scrollTo({ top: Math.max(0, absTop(el) - 8), behavior: 'auto' })
  }

  function jumpToHeading(index) {
    const entry = outline[Math.min(outline.length - 1, Math.max(0, index))]
    if (!entry) return
    window.scrollTo({ top: Math.max(0, absTop(entry.el) - 8), behavior: 'auto' })
  }

  function headingIndexFromScroll() {
    const y = window.scrollY + 4
    let idx = -1
    for (let i = 0; i < outline.length; i++) {
      if (absTop(outline[i].el) <= y) idx = i
      else break
    }
    return idx
  }

  // ------------------------------ progress ------------------------------

  function computeLocator() {
    const max = Math.max(1, document.documentElement.scrollHeight - window.innerHeight)
    const percent = Math.min(100, Math.max(0, Math.round((window.scrollY / max) * 100)))
    const idx = headingIndexFromScroll()
    if (idx >= 0) {
      const top = absTop(outline[idx].el)
      const next = outline[idx + 1] ? absTop(outline[idx + 1].el) : document.documentElement.scrollHeight
      const span = Math.max(1, next - top)
      const frac = Math.min(1, Math.max(0, (window.scrollY - top) / span))
      return { locator: `md:${idx + 1}:${frac.toFixed(4)}`, percent, page: idx + 1 }
    }
    const frac = Math.min(1, Math.max(0, window.scrollY / max))
    return { locator: `md:0:${frac.toFixed(4)}`, percent, page: 1 }
  }

  function parseLocator(locator) {
    if (!locator || !locator.startsWith('md:')) return null
    const parts = locator.split(':')
    const ordinal = Number(parts[1])
    const frac = Math.min(1, Math.max(0, Number(parts[2]) || 0))
    if (!Number.isFinite(ordinal)) return null
    return { ordinal, fraction: frac }
  }

  function jumpToLocator(locator) {
    const parsed = parseLocator(locator)
    if (!parsed) return false
    if (parsed.ordinal >= 1 && parsed.ordinal <= outline.length) {
      const top = absTop(outline[parsed.ordinal - 1].el)
      const next = outline[parsed.ordinal]
        ? absTop(outline[parsed.ordinal].el)
        : document.documentElement.scrollHeight
      const span = Math.max(1, next - top)
      window.scrollTo({ top: Math.max(0, top + parsed.fraction * span), behavior: 'auto' })
      return true
    }
    // Ordinal 0 (top of the file, or a document without headings): a share of the scroll range.
    const max = Math.max(1, document.documentElement.scrollHeight - window.innerHeight)
    window.scrollTo({ top: Math.min(max, parsed.fraction * max), behavior: 'auto' })
    return true
  }

  function scheduleSave() {
    if (!progressPageId && !pageId) return
    if (saveTimer) clearTimeout(saveTimer)
    saveTimer = setTimeout(() => {
      saveTimer = 0
      const pos = computeLocator()
      if (!pos) return
      const key = `${pos.locator}|${pos.percent}`
      if (key === lastSaved) return
      lastSaved = key
      ask('/set_progress', {
        page_id: progressPageId || pageId,
        locator: pos.locator,
        percent: pos.percent,
      })
    }, 350)
  }

  function onScroll() {
    if (scrollScheduled) return
    scrollScheduled = true
    requestAnimationFrame(() => {
      scrollScheduled = false
      scheduleSave()
    })
  }

  function readHashLocator() {
    const pick = (text) => {
      const m = String(text || '').match(/#skiff=([^&]+)/)
      if (!m) return ''
      return safeDecode(m[1])
    }
    return pick(location.hash) || pick(meta.url)
  }

  function restorePosition() {
    window.requestAnimationFrame(() => {
      const target = readHashLocator()
      if (target && jumpToLocator(target)) return
      if (saved && saved.progress && saved.progress.startsWith('md:')) {
        if (jumpToLocator(saved.progress)) return
      }
      if (saved && saved.percent > 0) {
        const max = Math.max(0, document.documentElement.scrollHeight - window.innerHeight)
        window.scrollTo({ top: (max * saved.percent) / 100, behavior: 'auto' })
      }
    })
  }

  // ------------------------------ chapters / toc ------------------------------

  function currentChapterPath() {
    const idx = headingIndexFromScroll()
    if (idx >= 0) return { title: outline[idx].title, path: outline[idx].path }
    const label = bookTitle || 'Top'
    return { title: label, path: [label] }
  }

  function stepChapter(dir) {
    if (!outline.length) {
      window.scrollBy(0, dir * Math.round(window.innerHeight * 0.9))
      return
    }
    const cur = headingIndexFromScroll()
    const start = cur < 0 ? (dir > 0 ? -1 : 0) : cur
    jumpToHeading(Math.min(outline.length - 1, Math.max(0, start + dir)))
  }

  function defineTocCommand() {
    if (!window.__skiff_commands) return
    const rowsFor = (arg) => {
      const q = String(arg || '').trim().toLowerCase()
      const out = []
      for (const entry of outline) {
        if (out.length >= 300) break
        if (q && !`${entry.title} ${entry.index + 1}`.toLowerCase().includes(q)) continue
        out.push({
          label: '　'.repeat(Math.max(0, entry.level - 1)) + entry.title,
          desc: '',
          value: String(entry.index),
          kind: 'chapter',
        })
      }
      return out
    }
    window.__skiff_commands.define({
      name: 'toc',
      desc: 'jump to a heading',
      placeholder: () => 'heading title',
      preview: (arg) => rowsFor(arg),
      complete: async (arg) => rowsFor(arg),
      delay: 0,
      run: (arg, item) => {
        if (item && item.kind === 'chapter') {
          jumpToHeading(Number(item.value))
          return
        }
        const text = String(arg || '').trim()
        if (!text || !outline.length) return
        if (/^\d+$/.test(text)) {
          jumpToHeading(Number(text) - 1)
          return
        }
        const lower = text.toLowerCase()
        const match = outline.find((entry) => entry.title.toLowerCase().includes(lower))
        if (match) jumpToHeading(match.index)
      },
    })
  }

  // ------------------------------ zoom / keys / export ------------------------------

  function applyFont() {
    const px = Math.round(baseFontSize * zoom * 100) / 100
    document.documentElement.style.setProperty('--md-font-size', px + 'px')
  }

  function setZoom(next) {
    const clamped = Math.min(4, Math.max(0.25, next))
    if (clamped === zoom) return
    const pos = computeLocator()
    zoom = clamped
    applyFont()
    if (pos) jumpToLocator(pos.locator)
  }

  window.__skiff_reader = (op, arg) => {
    try {
      if (op === 'toc') {
        if (window.__skiff_omnibar) window.__skiff_omnibar('toc')
        return
      }
      if (op === 'next') return stepChapter(1)
      if (op === 'prev') return stepChapter(-1)
      if (op === 'zoomin') return setZoom(zoom * 1.15)
      if (op === 'zoomout') return setZoom(zoom / 1.15)
      if (op === 'zoomreset') return setZoom(1)
      if (op === 'bookmark') return bookmarkCurrent()
      if (op === 'goto') {
        setTimeout(() => jumpToLocator(arg), 60)
        return
      }
    } catch (e) {
      if (window.__skiff_message) window.__skiff_message('reader: ' + (e && e.message ? e.message : e))
    }
  }

  async function bookmarkCurrent() {
    if (!pageId) return
    const pos = computeLocator()
    if (!pos) return
    const chapter = currentChapterPath()
    const answer = await ask('/bookmark', {
      page_id: pageId,
      title: chapter.title,
      path: chapter.path,
      locator: pos.locator,
      percent: pos.percent,
    })
    if (window.__skiff_message) {
      if (answer && answer.ok) window.__skiff_message('bookmarked ' + chapter.title)
      else window.__skiff_message('bookmark failed: ' + ((answer && answer.err) || 'no answer'))
    }
  }

  // `M`: back to the page this markdown came from (frontmatter's url).
  window.__skiff_md_source = () => {
    if (!mdSource) {
      if (window.__skiff_message) window.__skiff_message('this document names no source')
      return
    }
    location.href = mdSource
  }

  // `m` on a markdown document exports the source body itself (the reader adds the frontmatter).
  window.__skiff_book_markdown = async () => {
    const title = bookTitle || meta.title || 'document'
    const markdown = String(mdBody || '').trimEnd() + '\n'
    if (!markdown.trim()) return { ok: false, err: 'nothing to export' }
    return { ok: true, markdown, url: docBase, title, filename: '{title}' }
  }

  window.__skiff_reader_info = () => ({
    page: Math.max(0, headingIndexFromScroll()) + 1,
    total: Math.max(1, outline.length),
  })

  // ------------------------------ boot ------------------------------

  applyFont()
  defineTocCommand()
  window.addEventListener('scroll', onScroll, { passive: true })
  setStatus('')
  restorePosition()

  // The off-screen collector settles a reader capture on this signal instead of a fixed timer.
  // Wait for the first paint of the content, and for the document's fonts and images (bounded, so
  // one stalled image cannot hold a capture), then report through the page channel. A visible
  // window answers it as a local no-op.
  const signalPainted = () => {
    const send = () => {
      try {
        if (typeof window.__skiff_invoke === 'function') {
          window.__skiff_invoke(0, JSON.stringify({ verb: '/reader_painted' }))
        }
      } catch (_) {}
    }
    const afterPaint = () => requestAnimationFrame(() => requestAnimationFrame(send))
    const waits = []
    try {
      if (document.fonts && document.fonts.ready) waits.push(document.fonts.ready)
    } catch (_) {}
    for (const img of article.querySelectorAll('img')) {
      if (img.complete && img.naturalWidth) continue
      waits.push(
        new Promise((resolve) => {
          img.addEventListener('load', resolve, { once: true })
          img.addEventListener('error', resolve, { once: true })
        }),
      )
    }
    if (!waits.length) {
      afterPaint()
      return
    }
    Promise.race([
      Promise.all(waits),
      new Promise((resolve) => setTimeout(resolve, 800)),
    ]).then(afterPaint, afterPaint)
  }
  signalPainted()
}
