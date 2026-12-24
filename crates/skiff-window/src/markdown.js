// The page as markdown. Ported from mudra's extension (frontend/extension/content.js), because the DOM
// only exists here: skiffd owns where the file lands and what the frontmatter says, and never parses HTML.
//
// The rules come from the daemon (`/extract_for {url}` → defaults, config file, then the store's
// `tpl:` / `site:` rows), because the page cannot read the store and the daemon cannot see the DOM. The
// defaults below are what a page uses if no answer arrives — an export with the built-in selectors is
// better than a failed export.
//
// Why markdown at all, and why here: ADR-0007 -- text does not need off-screen rendering. `document` is
// already in the tab, so extraction costs a walk, not a second render.
(() => {
  if (window.__skiff_markdown) return

  const RULES = {
    content: 'article, main, [role=main]',
    drop: 'nav, aside, footer, header, form, .ad, [aria-hidden=true]',
    // A CSS selector for cover/hero images to leave out of the capture (`.cover`, `.hero`, …): the
    // page's content pictures stay, its title art does not.
    cover: '',
    images: 'keep', // keep | drop | link
    links: 'keep', // keep | strip
    minWidth: 120,
    minHeight: 120,
    maxImages: 200,
    h1: false,
    meta: 'site', // comma list drawn from author, published, site, url
    filename: '{title}',
  }

  function absorb(rules) {
    if (!rules || typeof rules !== 'object') return
    for (const key of Object.keys(RULES)) {
      if (rules[key] !== undefined && rules[key] !== null && rules[key] !== '') RULES[key] = rules[key]
    }
  }

  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'IFRAME', 'SVG', 'CANVAS', 'OBJECT',
    'EMBED', 'INPUT', 'BUTTON', 'SELECT', 'TEXTAREA', 'AUDIO', 'VIDEO'])
  const BLOCK = new Set(['P', 'DIV', 'SECTION', 'ARTICLE', 'MAIN', 'HEADER', 'FOOTER', 'ASIDE', 'FIGURE',
    'FIGCAPTION', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'PRE', 'TABLE',
    'THEAD', 'TBODY', 'TR', 'TD', 'TH', 'HR', 'DL', 'DT', 'DD', 'ADDRESS', 'DETAILS', 'SUMMARY',
    'FIELDSET', 'FORM'])

  const style = (el) => {
    try {
      return getComputedStyle(el)
    } catch {
      return null
    }
  }
  const shown = (el) => {
    if (el.hasAttribute('hidden') || el.getAttribute('aria-hidden') === 'true') return false
    const st = style(el)
    return !st || (st.display !== 'none' && st.visibility !== 'hidden')
  }
  const esc = (s) => s.replace(/\\/g, '\\\\').replace(/`/g, '\\`').replace(/\[/g, '\\[').replace(/\]/g, '\\]')
  const space = (s) => s.replace(/\s+/g, ' ')

  function url(raw) {
    const s = String(raw || '').trim()
    if (!s || /^(javascript|data|blob):/i.test(s)) return null
    try {
      return new URL(s, document.baseURI).href
    } catch {
      return null
    }
  }

  function image(el, st) {
    const cap = Number(RULES.maxImages)
    if (RULES.images === 'drop' || (Number.isFinite(cap) && st.images >= cap)) return ''
    if (RULES.cover) {
      try {
        if (el.closest(RULES.cover)) return ''
      } catch (_) {}
    }
    let raw = el.currentSrc || el.getAttribute('src') || ''
    // Lazy-loaded pages park the real address in data-*; the src is a spacer.
    if (!raw || /^(data|blob):/i.test(raw)) {
      raw = el.getAttribute('data-src') || el.getAttribute('data-original') || el.getAttribute('data-lazy-src') || ''
    }
    const src = url(raw)
    if (!src || !/^https?:/i.test(src)) return ''
    const nw = el.naturalWidth || 0
    const nh = el.naturalHeight || 0
    // An image that has not painted has no natural size: keep it rather than guess. The size rules are for
    // icons and tracking pixels, and those do have one.
    if ((nw && nw < Number(RULES.minWidth || 0)) || (nh && nh < Number(RULES.minHeight || 0))) return ''
    if (st.seen.has(src)) return ''
    st.seen.add(src)
    st.images += 1
    const alt = space(el.getAttribute('alt') || '').replace(/[\[\]]/g, '')
    // Capture mode (the hidden collector): keep the markdown independent of the network — the
    // picture becomes a token the daemon rewrites to a content-addressed `assets/<sha>` link.
    if (st.tokenize && RULES.images !== 'link') {
      const idx = st.assets.length
      st.assets.push(src)
      return `![${alt}](skiff-asset:${idx})`
    }
    const mark = `![${alt}](${src})`
    // `link` keeps the document readable without the picture: the reader can open it, the page does not
    // carry a hundred inline images.
    return RULES.images === 'link' ? `[${alt || 'image'}](${src})` : mark
  }

  function inlineNode(el, st) {
    const tag = el.tagName
    if (SKIP.has(tag) || st.skip.has(el) || !shown(el)) return ''
    if (tag === 'BR') return '  \n'
    if (tag === 'IMG') return image(el, st)
    if (tag === 'UL' || tag === 'OL') return '' // lists belong to the block walker
    if (tag === 'A') {
      const raw = el.getAttribute('href') || ''
      const text = inline(el, st).trim()
      if (!raw || raw.startsWith('#')) return text
      const href = url(raw)
      if (RULES.links === 'strip') return text
      return href && /^(https?:|mailto:)/i.test(href) ? (text ? `[${text}](${href})` : '') : text
    }
    if (tag === 'CODE') return '`' + space(el.textContent).replace(/`/g, "'") + '`'
    if (tag === 'STRONG' || tag === 'B') {
      const t = inline(el, st).trim()
      return t ? `**${t}**` : ''
    }
    if (tag === 'EM' || tag === 'I') {
      const t = inline(el, st).trim()
      return t ? `*${t}*` : ''
    }
    if (tag === 'DEL' || tag === 'S') {
      const t = inline(el, st).trim()
      return t ? `~~${t}~~` : ''
    }
    // Anything else (span, div inside a paragraph, p inside an li) flattens.
    return inline(el, st)
  }

  function inline(node, st) {
    let out = ''
    for (const child of node.childNodes) {
      if (child.nodeType === Node.TEXT_NODE) out += esc(space(child.nodeValue))
      else if (child.nodeType === Node.ELEMENT_NODE) out += inlineNode(child, st)
    }
    return out
  }

  function list(el, st, depth) {
    const ordered = el.tagName === 'OL'
    let n = parseInt(el.getAttribute('start') || '1', 10)
    if (!Number.isFinite(n)) n = 1
    const lines = []
    for (const li of el.children) {
      if (li.tagName !== 'LI' || st.skip.has(li) || !shown(li)) continue
      const text = inline(li, st).trim()
      const subs = [...li.children].filter((c) => c.tagName === 'UL' || c.tagName === 'OL')
      if (text) lines.push('  '.repeat(depth) + (ordered ? `${n++}. ` : '- ') + text)
      for (const sub of subs) {
        if (st.skip.has(sub) || !shown(sub)) continue
        lines.push(list(sub, st, text ? depth + 1 : depth))
      }
    }
    return lines.join('\n')
  }

  function table(el, st) {
    const rows = [...el.querySelectorAll('tr')].filter((r) => shown(r) && !st.skip.has(r))
    if (!rows.length) return ''
    const cells = (r) =>
      [...r.children]
        .filter((c) => c.tagName === 'TD' || c.tagName === 'TH')
        .map((c) => space(inline(c, st)).trim().replace(/\|/g, '\\|'))
    const head = cells(rows[0])
    if (!head.length) return ''
    const lines = [`| ${head.join(' | ')} |`, `| ${head.map(() => '---').join(' | ')} |`]
    for (const r of rows.slice(1)) lines.push(`| ${cells(r).join(' | ')} |`)
    return lines.join('\n')
  }

  function blocks(node, st) {
    const out = []
    let buf = ''
    const flush = () => {
      const t = buf.trim()
      if (t) out.push(t)
      buf = ''
    }
    function walk(parent) {
      for (const child of parent.childNodes) {
        if (child.nodeType === Node.TEXT_NODE) {
          buf += esc(space(child.nodeValue))
          continue
        }
        if (child.nodeType !== Node.ELEMENT_NODE) continue
        const tag = child.tagName
        if (SKIP.has(tag) || st.skip.has(child) || !shown(child)) continue
        if (tag === 'BR') {
          flush()
          continue
        }
        if (tag === 'IMG') {
          buf += image(child, st)
          continue
        }
        if (tag === 'HR') {
          flush()
          out.push('---')
          continue
        }
        if (/^H[1-6]$/.test(tag)) {
          flush()
          const t = inline(child, st).trim()
          if (t) out.push('#'.repeat(Number(tag[1])) + ' ' + t)
          continue
        }
        if (tag === 'P') {
          flush()
          const t = inline(child, st).trim()
          if (t) out.push(t)
          continue
        }
        if (tag === 'UL' || tag === 'OL') {
          flush()
          const t = list(child, st, 0)
          if (t) out.push(t)
          continue
        }
        if (tag === 'BLOCKQUOTE') {
          flush()
          const inner = blocks(child, st).join('\n\n')
          if (inner) out.push(inner.split('\n').map((l) => '> ' + l).join('\n'))
          continue
        }
        if (tag === 'PRE') {
          flush()
          const code = child.textContent.replace(/\n$/, '')
          if (!code.trim()) continue
          const codeEl = child.querySelector('code')
          const cls = String((codeEl || child).className || '')
          const lang = (cls.match(/language-([\w-]+)/) || [])[1] || ''
          const fence = code.includes('```') ? '````' : '```'
          out.push(`${fence}${lang}\n${code}\n${fence}`)
          continue
        }
        if (tag === 'TABLE') {
          flush()
          const t = table(child, st)
          if (t) out.push(t)
          continue
        }
        if (BLOCK.has(tag)) {
          flush()
          walk(child)
          continue
        }
        buf += inlineNode(child, st)
      }
      flush()
    }
    walk(node)
    return out
  }

  // What the page says about itself. Only what it declares: a guessed author is worse than no author.
  function meta() {
    const pick = (sel, attr) => {
      const el = document.querySelector(sel)
      if (!el) return ''
      return (attr ? el.getAttribute(attr) : el.textContent) || ''
    }
    const found = {
      author: (
        pick('meta[name="author"]', 'content') ||
        pick('meta[property="article:author"]', 'content') ||
        pick('[rel=author]') ||
        pick('.byline, .author') ||
        ''
      ).trim(),
      published: (
        pick('meta[property="article:published_time"]', 'content') ||
        pick('meta[name="date"]', 'content') ||
        pick('time[datetime]', 'datetime') ||
        ''
      ).trim(),
      site: location.hostname,
      url: location.href,
    }
    const wanted = String(RULES.meta || '')
      .split(',')
      .map((name) => name.trim())
      .filter(Boolean)
    if (!wanted.length) return found
    const out = {}
    for (const name of wanted) if (found[name] !== undefined) out[name] = found[name]
    return out
  }

  function pageAsMarkdown(opts) {
    const st = { skip: new Set(), seen: new Set(), images: 0, assets: [], tokenize: !!(opts && opts.tokenize) }
    let root = null
    for (const sel of RULES.content.split(',').map((s) => s.trim()).filter(Boolean)) {
      try {
        const el = document.querySelector(sel)
        if (el) {
          root = el
          break
        }
      } catch {
        // one bad selector does not stop the chain
      }
    }
    if (!root) root = document.querySelector('article, main, [role=main]') || document.body
    for (const sel of RULES.drop.split(',').map((s) => s.trim()).filter(Boolean)) {
      try {
        root.querySelectorAll(sel).forEach((el) => st.skip.add(el))
      } catch {
        // same
      }
    }
    let body = blocks(root, st).join('\n\n').replace(/\n{3,}/g, '\n\n').trim() + '\n'
    if (RULES.h1 && document.title) body = `# ${document.title.trim()}\n\n` + body
    return { markdown: body, meta: meta(), assets: st.assets }
  }

  // The export: the page says what it is, skiffd decides where it lands.
  // One question to the daemon, then convert. The page cannot read the store; the store cannot see the DOM.
  function askDaemon(verb, extra) {
    if (!window.__skiff_invoke || !window.__skiff_on_answer) return Promise.resolve(null)
    const id = window.__skiff_id ? window.__skiff_id() : 0
    return new Promise((resolve) => {
      let settled = false
      window.__skiff_on_answer((answerId, answer) => {
        if (answerId !== id || settled) return
        settled = true
        resolve(answer)
      })
      window.__skiff_invoke(id, JSON.stringify({ verb, ...extra }))
      setTimeout(() => {
        if (!settled) {
          settled = true
          resolve(null)
        }
      }, 1200)
    })
  }

  function flash(text) {
    if (window.__skiff_message) window.__skiff_message(text)
  }

  async function writeExport(payload) {
    if (!window.__skiff_invoke || !window.__skiff_on_answer) return { ok: false, err: 'no channel' }
    const id = window.__skiff_id ? window.__skiff_id() : 0
    const answer = await new Promise((resolve) => {
      window.__skiff_on_answer((answerId, got) => {
        if (answerId === id) resolve(got)
      })
      window.__skiff_invoke(id, JSON.stringify({ verb: '/export_md', ...payload }))
    })
    const out = answer || { ok: false, err: 'no answer' }
    if (out.ok === false) flash('export failed: ' + (out.err || 'no answer'))
    else flash('saved → ' + (out.display || out.path || '?'))
    return out
  }

  async function exportMarkdown() {
    // The console is the UI, not a document. The reader page converts its own book.
    if (location.protocol === 'skiff:') {
      if (location.host === 'reader' && typeof window.__skiff_book_markdown === 'function') {
        flash('exporting markdown…')
        let got
        try {
          got = await window.__skiff_book_markdown()
        } catch (e) {
          flash('export failed: ' + (e && e.message ? e.message : e))
          return { ok: false, err: String((e && e.message) || e) }
        }
        if (!got || !String(got.markdown || '').trim()) {
          flash('nothing to export')
          return { ok: false, err: 'nothing to export' }
        }
        return writeExport({
          url: got.url || location.href,
          title: got.title || document.title || location.hostname,
          markdown: got.markdown,
          meta: got.meta || null,
          filename: got.filename || '{title}',
        })
      }
      const message = location.host === 'reader' ? 'book export is not available yet' : 'the console page is not exported'
      flash(message)
      return { ok: false, err: message }
    }
    flash('exporting markdown…')
    const rules = await askDaemon('/extract_for', { url: location.href })
    if (rules && rules.ok) absorb(rules.rules)
    const got = pageAsMarkdown()
    if (!got.markdown.trim()) {
      flash('nothing to export')
      return { ok: false, err: 'nothing to export' }
    }
    return writeExport({
      url: location.href,
      title: document.title || location.hostname,
      markdown: got.markdown,
      meta: got.meta,
      filename: RULES.filename,
    })
  }

  window.__skiff_export = exportMarkdown

  // The hidden collector's half: the page turns itself into markdown with image tokens and the
  // daemon (`/page_md_capture`) downloads the images, hashes them and writes pages/<id>/.
  window.__skiff_capture_now = () => {
    if (location.protocol === 'skiff:') return 'skip'
    const target = window.__skiff_capture || {}
    if (!target.page_id) return 'no-page'
    let got
    try {
      got = pageAsMarkdown({ tokenize: true })
    } catch (_) {
      return 'error'
    }
    if (!got.markdown.trim()) return 'empty'
    if (got.markdown.length > 1800000) return 'too-large'
    if (!window.__skiff_invoke) return 'no-channel'
    window.__skiff_invoke(
      window.__skiff_id ? window.__skiff_id() : 0,
      JSON.stringify({
        verb: '/page_md_capture',
        page_id: target.page_id,
        url: location.href,
        title: document.title || location.hostname,
        markdown: got.markdown,
        assets: got.assets || [],
      }),
    )
    return 'sent'
  }

  // The batch's two halves, split so that neither is async: the browser process already knows the rules
  // (`/extract_for` answered it directly), so it pushes them, then asks for the document with no round
  // trip in between. A page waiting on a promise it cannot see is a page that can hang a queue.
  window.__skiff_rules = (rules) => {
    absorb(rules)
    return JSON.stringify(RULES)
  }

  window.__skiff_export_now = () => {
    if (location.protocol === 'skiff:') return 'console'
    const got = pageAsMarkdown()
    if (!got.markdown.trim()) return 'empty'
    if (!window.__skiff_invoke) return 'no-channel'
    const payload = {
      verb: '/export_md',
      url: location.href,
      title: document.title || location.hostname,
      markdown: got.markdown,
      meta: got.meta,
      filename: RULES.filename,
    }
    if (window.__skiff_export_inline === true) payload.inline = true
    window.__skiff_invoke(
      window.__skiff_id ? window.__skiff_id() : 0,
      JSON.stringify(payload),
    )
    return 'sent'
  }
  // The console's markdown page: one key, the same `m` mudra used.
  addEventListener('keydown', (event) => {
    const target = event.target
    const typing =
      target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)
    if (typing || event.ctrlKey || event.metaKey || event.altKey) return
    if (event.key !== 'm') return
    event.preventDefault()
    exportMarkdown()
  })
  window.__skiff_markdown = true
})()
