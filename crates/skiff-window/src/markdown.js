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

  function pageAsMarkdown() {
    const st = { skip: new Set(), seen: new Set(), images: 0 }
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
    return { markdown: body, meta: meta() }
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
  // ---- markdown pages (`file://*.md`): the reader ---------------------------
  // Ported from mudra's content.js (mudra docs/ideas/md-brief.md §5): a page whose address ends in `.md` is
  // a document skiff wrote (an export, or a brief an agent filed). Chromium shows it as one <pre>;
  // rendering it here keeps the reader in the same codebase as the writer. The frontmatter at the
  // top is where `M` finds the page this came from — the body does not repeat the link, because a
  // second copy is a place to drift from.
  const isMarkdownPage = () =>
    location.protocol === 'file:' && /\.md$/i.test(location.pathname)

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
          const cls = fence.lang ? ` class="language-${fence.lang}"` : ''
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

  // The head the exporter writes: `---`, `key: value`, `---`. Only `url` is read at runtime.
  function mdFrontmatter(text) {
    const m = String(text).match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n?/)
    if (!m) return { meta: {}, body: text }
    const meta = {}
    for (const line of m[1].split(/\r?\n/)) {
      const kv = line.match(/^([A-Za-z_][\w-]*):\s*(.*)$/)
      if (!kv) continue
      meta[kv[1].toLowerCase()] = kv[2].trim().replace(/^"(.*)"$/, '$1')
    }
    return { meta, body: String(text).slice(m[0].length) }
  }

  const MD_PAGE_CSS = `
    :root { color-scheme: light dark; }
    body { margin: 0; background: Canvas; color: CanvasText; }
    .skiff-md { max-width: 34em; margin: 0 auto; padding: 2.5em 1.25em 7em;
      font: 16px/1.66 system-ui, -apple-system, "Noto Sans CJK SC", sans-serif; }
    .skiff-md h1, .skiff-md h2, .skiff-md h3, .skiff-md h4 { line-height: 1.28; margin: 1.7em 0 .55em; }
    .skiff-md h1 { font-size: 1.62em; } .skiff-md h2 { font-size: 1.3em; } .skiff-md h3 { font-size: 1.1em; }
    .skiff-md p { margin: 0 0 1em; }
    .skiff-md img { max-width: 100%; height: auto; border-radius: 3px; }
    .skiff-md pre { overflow-x: auto; padding: .8em 1em; border-radius: 6px;
      background: color-mix(in oklab, CanvasText 8%, Canvas); }
    .skiff-md code { font: .9em/1.45 ui-monospace, "JetBrains Mono", monospace; }
    .skiff-md :not(pre) > code { padding: .12em .38em; border-radius: 4px;
      background: color-mix(in oklab, CanvasText 8%, Canvas); }
    .skiff-md blockquote { margin: 0 0 1em; padding-left: 1em; border-left: 3px solid color-mix(in oklab, CanvasText 25%, Canvas);
      color: color-mix(in oklab, CanvasText 74%, Canvas); }
    .skiff-md table { border-collapse: collapse; margin: 0 0 1em; }
    .skiff-md th, .skiff-md td { padding: .35em .6em; border: 1px solid color-mix(in oklab, CanvasText 20%, Canvas); }
    .skiff-md a { color: inherit; text-underline-offset: 2px;
      text-decoration-color: color-mix(in oklab, CanvasText 40%, Canvas); }
    .skiff-md hr { border: 0; border-top: 1px solid color-mix(in oklab, CanvasText 18%, Canvas); margin: 2em 0; }
  `

  let mdSource = '' // the page this document came from, as its frontmatter recorded it

  function renderMarkdownPage() {
    const raw = (document.body && (document.body.innerText || document.body.textContent)) || ''
    if (!raw.trim()) return
    const { meta, body } = mdFrontmatter(raw)
    mdSource = meta.url || ''
    if (meta.title) document.title = meta.title
    const style = document.createElement('style')
    style.textContent = MD_PAGE_CSS
    ;(document.head || document.documentElement).append(style)
    // The first line the exporter writes is the headline it took from the page; the markdown
    // already carries it, so nothing is added on top.
    document.body.innerHTML = `<article class="skiff-md">${mdBodyHtml(body)}</article>`
    document.documentElement.dataset.skiffMd = '1'
  }

  // `M` on a rendered document goes back to where it came from. Only a document that names a source
  // answers; anything else says so instead of guessing at a url.
  function openMarkdownSource() {
    if (!mdSource) return flash('this document names no source')
    location.href = mdSource
  }
  window.__skiff_md_source = openMarkdownSource

  if (isMarkdownPage()) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', renderMarkdownPage, { once: true })
    } else {
      renderMarkdownPage()
    }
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
