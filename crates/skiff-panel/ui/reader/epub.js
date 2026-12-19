// EPUB backend for the reader page (ADR-0012, phase 2).
//
// An EPUB is a zip served entry by entry under `skiff://reader/doc/<id>/…`. The shell parses
// `META-INF/container.xml`, the OPF package (metadata, manifest, spine, TOC) through DOMParser and
// lays the spine out as same-origin iframes stacked in one outer scrolling document. Each XHTML/CSS
// response carries a CSP that forbids book scripts and remote assets; the parent shell measures and
// resizes the frames and turns in-book links into spine jumps.

export async function bootEpub(ctx) {
  const { docId, meta, pageId, progressPageId, saved, root, setStatus, ask, config } = ctx

  let bookTitle = meta.title || ''
  const baseFontSize = Math.min(32, Math.max(10, Number(config && config.fontSize) || 16))
  let zoom = Math.min(4, Math.max(0.25, Number(config && config.zoom) || 1))
  let manifest = new Map()
  let spine = []
  let pathToSpine = new Map()
  let outline = []
  let chapters = []
  let currentSpine = 0
  let lastSaved = ''
  let saveTimer = 0
  let scrollScheduled = false
  let observer = null

  const docPrefix = `/doc/${docId}/`

  function encodeEntry(entry) {
    return entry
      .split('/')
      .map((seg) => encodeURIComponent(seg))
      .join('/')
  }

  function entryUrl(entry, fragment) {
    let url = docPrefix + encodeEntry(entry)
    if (fragment) url += '#' + fragment
    return url
  }

  function safeDecode(text) {
    try {
      return decodeURIComponent(text)
    } catch (_) {
      return text
    }
  }

  function splitHref(href) {
    const hashAt = href.indexOf('#')
    let pathPart = hashAt >= 0 ? href.slice(0, hashAt) : href
    const fragment = hashAt >= 0 ? href.slice(hashAt + 1) : ''
    const qAt = pathPart.indexOf('?')
    if (qAt >= 0) pathPart = pathPart.slice(0, qAt)
    return { pathPart: safeDecode(pathPart), fragment }
  }

  function normalizePath(raw) {
    const parts = []
    for (const seg of String(raw || '').split('/')) {
      if (!seg || seg === '.') continue
      if (seg === '..') {
        if (!parts.length) return ''
        parts.pop()
        continue
      }
      parts.push(seg)
    }
    return parts.join('/')
  }

  function dirname(path) {
    const i = path.lastIndexOf('/')
    return i > 0 ? path.slice(0, i) : ''
  }

  function resolveEntry(baseDir, href) {
    const { pathPart, fragment } = splitHref(href)
    const joined = pathPart.startsWith('/')
      ? normalizePath(pathPart)
      : normalizePath(baseDir ? `${baseDir}/${pathPart}` : pathPart)
    return { entry: joined, fragment }
  }

  async function fetchText(entry, optional = false) {
    let res
    try {
      res = await fetch(entryUrl(entry))
    } catch (e) {
      if (optional) return null
      throw new Error(`cannot read ${entry}: ${e && e.message ? e.message : e}`)
    }
    if (res.status === 404 && optional) return null
    if (!res.ok) {
      if (optional) return null
      throw new Error(`cannot read ${entry} (HTTP ${res.status})`)
    }
    return res.text()
  }

  function parseXml(text, mime = 'application/xml') {
    return new DOMParser().parseFromString(text, mime)
  }

  function parseMarkup(text) {
    let doc = parseXml(text, 'application/xhtml+xml')
    if (doc && doc.getElementsByTagName('parsererror').length) {
      doc = parseXml(text, 'text/html')
    }
    return doc
  }

  function firstByLocal(node, local) {
    if (!node) return null
    const list = node.getElementsByTagNameNS('*', local)
    return list && list.length ? list[0] : null
  }

  function directChildren(parent, local) {
    const out = []
    for (const child of parent?.children || []) {
      if (child.localName === local || child.tagName === local) out.push(child)
    }
    return out
  }

  function collapse(text) {
    return String(text || '')
      .replace(/\s+/g, ' ')
      .trim()
  }

  // ------------------------------ package ------------------------------

  setStatus('opening…')

  const containerText = await fetchText('META-INF/container.xml')
  const containerDoc = parseXml(containerText)
  if (containerDoc.getElementsByTagName('parsererror').length) {
    throw new Error('container.xml is not valid XML')
  }
  const rootfile = firstByLocal(containerDoc, 'rootfile')
  const fullPath = rootfile && rootfile.getAttribute('full-path')
  if (!fullPath) throw new Error('EPUB has no rootfile in container.xml')

  const opfEntry = normalizePath(safeDecode(fullPath))
  const opfDir = dirname(opfEntry)
  const opfText = await fetchText(opfEntry)
  const opfDoc = parseXml(opfText)
  if (opfDoc.getElementsByTagName('parsererror').length) {
    throw new Error('OPF is not valid XML')
  }

  // DRM and fixed layout are refused with a clear message instead of half-rendering the book.
  const rights = await fetchText('META-INF/rights.xml', true)
  if (rights != null) throw new Error('DRM-protected EPUB is not supported')
  const encryption = await fetchText('META-INF/encryption.xml', true)
  if (encryption) {
    const encDoc = parseXml(encryption)
    for (const data of encDoc.getElementsByTagNameNS('*', 'EncryptedData')) {
      const method = firstByLocal(data, 'EncryptionMethod')
      const algorithm = (method && method.getAttribute('Algorithm')) || ''
      // Font obfuscation is allowed; content encryption is not.
      if (!/idpf\.org\/2008\/embedding|adobe\.com\/pdf\/enc/i.test(algorithm)) {
        throw new Error('encrypted EPUB is not supported')
      }
    }
  }

  let fixed = false
  for (const m of opfDoc.getElementsByTagNameNS('*', 'meta')) {
    if ((m.getAttribute('property') || '') === 'rendition:layout' && /pre-paginated/i.test(m.textContent || '')) {
      fixed = true
    }
  }
  if (fixed) throw new Error('fixed-layout EPUB is not supported')

  const metadata = firstByLocal(opfDoc, 'metadata')
  const titleEl = firstByLocal(metadata || opfDoc, 'title')
  const opfTitle = titleEl ? collapse(titleEl.textContent) : ''
  if (opfTitle) {
    bookTitle = opfTitle
  }
  document.title = bookTitle || meta.title || 'reader'

  const manifestEl = firstByLocal(opfDoc, 'manifest')
  if (!manifestEl) throw new Error('EPUB OPF has no manifest')
  for (const item of directChildren(manifestEl, 'item')) {
    const id = item.getAttribute('id')
    const href = item.getAttribute('href')
    if (!id || !href) continue
    const { entry } = resolveEntry(opfDir, href)
    if (!entry) continue
    manifest.set(id, {
      id,
      href,
      entry,
      media: item.getAttribute('media-type') || '',
      properties: (item.getAttribute('properties') || '').split(/\s+/).filter(Boolean),
    })
  }

  const spineEl = firstByLocal(opfDoc, 'spine')
  if (!spineEl) throw new Error('EPUB OPF has no spine')
  for (const itemref of directChildren(spineEl, 'itemref')) {
    const idref = itemref.getAttribute('idref')
    if (!idref) continue
    if ((itemref.getAttribute('linear') || 'yes').toLowerCase() === 'no') continue
    const props = (itemref.getAttribute('properties') || '').split(/\s+/).filter(Boolean)
    if (props.includes('rendition:layout-pre-paginated')) {
      throw new Error('fixed-layout EPUB is not supported')
    }
    const item = manifest.get(idref)
    if (!item || !item.entry) continue
    spine.push({
      index: spine.length,
      idref,
      entry: item.entry,
      media: item.media,
      properties: props,
      url: entryUrl(item.entry),
    })
  }
  if (!spine.length) throw new Error('EPUB spine is empty')
  for (const section of spine) {
    if (!pathToSpine.has(section.entry)) pathToSpine.set(section.entry, section.index)
  }

  // ------------------------------ outline ------------------------------

  const tocId = spineEl.getAttribute('toc')
  const navItem = [...manifest.values()].find((item) => item.properties.includes('nav')) || null
  const ncxItem =
    (tocId && manifest.get(tocId)) ||
    [...manifest.values()].find((item) => item.media.toLowerCase().includes('dtbncx')) ||
    null

  function targetFromHref(baseEntry, href) {
    const { entry, fragment } = resolveEntry(dirname(baseEntry), href)
    const idx = pathToSpine.get(entry)
    if (idx == null) return null
    return { spine: idx + 1, fragment }
  }

  function walkNav(container, baseEntry, out, level = 0, parentPath = []) {
    for (const li of Array.from(container?.children || []).filter((c) => c.localName === 'li')) {
      const kids = Array.from(li.children || [])
      const labelEl =
        kids.find((c) => c.localName === 'a') ||
        kids.find((c) => c.localName === 'span') ||
        kids.find((c) => c.localName === 'label')
      const title = labelEl ? collapse(labelEl.textContent) : ''
      const href = labelEl && labelEl.localName === 'a' ? labelEl.getAttribute('href') || '' : ''
      const path = title ? parentPath.concat([title]) : parentPath
      if (title && href) {
        const target = targetFromHref(baseEntry, href)
        if (target) {
          out.push({ title, level, path, spine: target.spine, fragment: target.fragment })
        }
      }
      const nested = kids.find((c) => c.localName === 'ol') || kids.find((c) => c.localName === 'ul')
      if (nested) walkNav(nested, baseEntry, out, level + 1, path)
    }
  }

  async function parseNav(item) {
    const text = await fetchText(item.entry)
    const doc = parseMarkup(text)
    const navs = Array.from(doc.getElementsByTagNameNS('*', 'nav'))
    const nav =
      navs.find((n) => /(^|\s)toc(\s|$)/.test(n.getAttribute('epub:type') || n.getAttribute('type') || '')) ||
      navs[0]
    if (!nav) return []
    const list = firstByLocal(nav, 'ol') || firstByLocal(nav, 'ul')
    if (!list) return []
    const out = []
    walkNav(list, item.entry, out)
    return out
  }

  function walkNcx(parent, baseEntry, out, level = 0, parentPath = []) {
    for (const point of directChildren(parent, 'navPoint')) {
      const label = firstByLocal(point, 'navLabel')
      const textEl = label ? firstByLocal(label, 'text') : null
      const title = textEl ? collapse(textEl.textContent) : ''
      const content = directChildren(point, 'content')[0]
      const src = content ? content.getAttribute('src') || '' : ''
      const path = title ? parentPath.concat([title]) : parentPath
      if (title && src) {
        const target = targetFromHref(baseEntry, src)
        if (target) {
          out.push({ title, level, path, spine: target.spine, fragment: target.fragment })
        }
      }
      walkNcx(point, baseEntry, out, level + 1, path)
    }
  }

  async function parseNcx(item) {
    const text = await fetchText(item.entry)
    const doc = parseXml(text)
    const navMap = firstByLocal(doc, 'navMap')
    if (!navMap) return []
    const out = []
    walkNcx(navMap, item.entry, out)
    return out
  }

  let collected = []
  if (navItem) {
    try {
      collected = await parseNav(navItem)
    } catch (e) {
      console.warn('epub nav parse failed', e)
    }
  }
  if (!collected.length && ncxItem) {
    try {
      collected = await parseNcx(ncxItem)
    } catch (e) {
      console.warn('epub ncx parse failed', e)
    }
  }
  outline = collected.map((entry, index) => ({ ...entry, index }))

  // ------------------------------ layout ------------------------------

  chapters = spine.map((section, index) => {
    const el = document.createElement('div')
    el.className = 'epub-chapter'
    el.dataset.spine = String(index + 1)
    const placeholder = Math.round(Math.max(360, (window.innerHeight || 900) * 0.72))
    el.style.height = placeholder + 'px'
    root.appendChild(el)
    return {
      index,
      el,
      entry: section.entry,
      url: section.url,
      iframe: null,
      loading: null,
      loaded: false,
      doc: null,
      height: placeholder,
      resizeObserver: null,
    }
  })

  function setChapterHeight(ch, height) {
    const next = Math.max(80, Math.min(400000, Math.ceil(height)))
    if (Math.abs(next - ch.height) < 1) return
    ch.height = next
    if (ch.iframe) ch.iframe.style.height = next + 'px'
    ch.el.style.height = next + 'px'
  }

  function measureChapter(ch) {
    const doc = ch.iframe && ch.iframe.contentDocument
    if (!doc) return 0
    const de = doc.documentElement
    const body = doc.body
    const height = Math.max(
      de ? de.scrollHeight : 0,
      de && de.getBoundingClientRect ? de.getBoundingClientRect().height : 0,
      body ? body.scrollHeight : 0,
      body && body.getBoundingClientRect ? body.getBoundingClientRect().height : 0,
      120,
    )
    setChapterHeight(ch, height)
    return height
  }

  /// Apply `reader { fontSize, zoom }` inside a chapter document: the book's own font sizing still
  /// works relatively, but the base size and zoom scale the whole chapter.
  function applyChapterConfig(ch) {
    const doc = ch && ch.doc
    if (!doc || !doc.documentElement) return
    let style = doc.getElementById('skiff-reader-config')
    if (!style) {
      style = doc.createElement('style')
      style.id = 'skiff-reader-config'
      ;(doc.head || doc.documentElement).appendChild(style)
    }
    const px = Math.round(baseFontSize * zoom * 100) / 100
    style.textContent = `html, body { font-size: ${px}px !important; }`
  }

  function setZoom(next) {
    const clamped = Math.min(4, Math.max(0.25, next))
    if (clamped === zoom) return
    const pos = computeLocator()
    zoom = clamped
    for (const ch of chapters) {
      if (!ch.loaded) continue
      applyChapterConfig(ch)
      measureChapter(ch)
    }
    if (pos) {
      const ch = chapters[pos.page - 1]
      if (ch) {
        const frac = Number((pos.locator.split(':')[2] || '0')) || 0
        window.scrollTo({ top: Math.max(0, ch.el.offsetTop + frac * ch.height), behavior: 'auto' })
        currentSpine = pos.page - 1
      }
    }
  }

  function ensureChapter(index) {
    const ch = chapters[index]
    if (!ch) return Promise.resolve(null)
    if (ch.loading) return ch.loading
    if (ch.loaded) return Promise.resolve(ch)
    ch.loading = new Promise((resolve) => {
      const iframe = document.createElement('iframe')
      iframe.className = 'epub-frame'
      iframe.title = `Section ${index + 1}`
      let settled = false
      const done = (ok) => {
        if (settled) return
        settled = true
        if (ok) {
          ch.doc = iframe.contentDocument
          ch.loaded = true
          applyChapterConfig(ch)
          measureChapter(ch)
          installChapterHandlers(ch)
        } else {
          ch.el.dataset.error = 'chapter failed to load'
          setChapterHeight(ch, 140)
        }
        resolve(ch)
      }
      iframe.addEventListener('load', () => done(true), { once: true })
      iframe.addEventListener('error', () => done(false), { once: true })
      ch.iframe = iframe
      iframe.src = ch.url
      ch.el.appendChild(iframe)
    })
    return ch.loading
  }

  function installChapterHandlers(ch) {
    const doc = ch.doc
    if (!doc) return
    const win = doc.defaultView
    if (win && win.ResizeObserver) {
      try {
        ch.resizeObserver = new win.ResizeObserver(() => measureChapter(ch))
        ch.resizeObserver.observe(doc.documentElement)
        if (doc.body) ch.resizeObserver.observe(doc.body)
      } catch (_) {}
    }

    doc.addEventListener('click', (e) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
      const anchor = e.target && e.target.closest ? e.target.closest('a[href]') : null
      if (!anchor) return
      const href = anchor.getAttribute('href') || ''
      if (!href || /^javascript:/i.test(href)) return
      if (href.startsWith('#')) {
        e.preventDefault()
        void jumpToChapter(ch.index, href.slice(1))
        return
      }
      const target = resolveEntry(dirname(ch.entry), href)
      const targetSpine = pathToSpine.get(target.entry)
      if (targetSpine != null) {
        e.preventDefault()
        void jumpToChapter(targetSpine, target.fragment)
        return
      }
      let abs
      try {
        abs = new URL(href, ch.url)
      } catch (_) {
        return
      }
      if (abs.protocol === 'http:' || abs.protocol === 'https:' || abs.protocol === 'mailto:') {
        e.preventDefault()
        window.location.href = abs.href
        return
      }
      if (abs.protocol === 'skiff:') {
        // A resource or non-spine document link: do not let the chapter iframe navigate away from
        // the reader shell.
        e.preventDefault()
      }
    })
  }

  function findAnchorOffset(ch, fragment) {
    if (!fragment || !ch.doc) return 0
    const id = safeDecode(fragment)
    let el = null
    try {
      el = ch.doc.getElementById(id)
    } catch (_) {}
    if (!el) {
      try {
        const escaped = window.CSS && CSS.escape ? CSS.escape(id) : id.replace(/"/g, '\\"')
        el = ch.doc.querySelector(`[name="${escaped}"]`)
      } catch (_) {}
    }
    if (!el || !el.getBoundingClientRect) return 0
    const doc = ch.doc
    const top = el.getBoundingClientRect().top + (doc.documentElement.scrollTop || 0)
    return Number.isFinite(top) && top > 0 ? top : 0
  }

  async function jumpToChapter(index, fragment) {
    const idx = Math.max(0, Math.min(spine.length - 1, index))
    await ensureChapter(idx)
    const ch = chapters[idx]
    if (!ch) return
    const anchor = fragment ? findAnchorOffset(ch, fragment) : 0
    window.scrollTo({ top: Math.max(0, ch.el.offsetTop + anchor), behavior: 'auto' })
    currentSpine = idx
  }

  async function layoutUpTo(index) {
    const limit = Math.max(0, Math.min(spine.length - 1, index))
    for (let i = 0; i <= limit; i += 8) {
      const batch = []
      for (let j = i; j <= limit && j < i + 8; j++) batch.push(ensureChapter(j))
      await Promise.all(batch)
    }
  }

  function parseLocator(locator) {
    if (!locator || !locator.startsWith('epub:')) return null
    const parts = locator.split(':')
    const num = Number(parts[1]) || 1
    const frac = Math.min(1, Math.max(0, Number(parts[2]) || 0))
    const section = Math.max(1, Math.min(spine.length, num))
    return { index: section - 1, fraction: frac }
  }

  async function jumpToLocator(locator) {
    const parsed = parseLocator(locator)
    if (!parsed) return false
    await layoutUpTo(parsed.index)
    const ch = chapters[parsed.index]
    if (!ch) return false
    window.scrollTo({
      top: Math.max(0, ch.el.offsetTop + parsed.fraction * ch.height),
      behavior: 'auto',
    })
    currentSpine = parsed.index
    return true
  }

  function readHashLocator() {
    const hash = location.hash || ''
    const m = hash.match(/^#skiff=([^&]+)/)
    if (!m) return ''
    return safeDecode(m[1])
  }

  function spineFromScroll() {
    const y = window.scrollY + 4
    let found = 0
    for (const ch of chapters) {
      if (ch.el.offsetTop <= y) found = ch.index
      else break
    }
    return found
  }

  async function currentChapterPath() {
    currentSpine = spineFromScroll()
    const sectionNo = currentSpine + 1
    const ch = chapters[currentSpine]
    await ensureChapter(currentSpine)
    const chTop = ch ? ch.el.offsetTop : 0
    const currentAbs = window.scrollY
    let picked = -1
    for (let i = 0; i < outline.length; i++) {
      const entry = outline[i]
      if (!(entry.spine > 0 && entry.spine <= sectionNo)) continue
      if (entry.spine < sectionNo) {
        picked = i
        continue
      }
      // Same spine: an entry with a fragment counts only once its anchor has been reached, so the
      // top of Chapter Two is Chapter Two, not the first section nested inside it.
      if (!entry.fragment) {
        picked = i
      } else if (ch && chTop + findAnchorOffset(ch, entry.fragment) <= currentAbs + 4) {
        picked = i
      }
    }
    if (picked >= 0) {
      return { title: outline[picked].title, path: outline[picked].path }
    }
    const label = `Section ${sectionNo}`
    return { title: label, path: [label] }
  }

  function stepChapter(dir) {
    currentSpine = spineFromScroll()
    const sectionNo = currentSpine + 1
    if (outline.length) {
      const stops = []
      for (const entry of outline) {
        if (entry.spine > 0 && !stops.some((s) => s.spine === entry.spine)) stops.push(entry)
      }
      if (stops.length) {
        let stop = -1
        for (let i = 0; i < stops.length; i++) {
          if (stops[i].spine <= sectionNo) stop = i
        }
        const next = Math.min(stops.length - 1, Math.max(0, stop + dir))
        if (stops[next]) {
          void jumpToChapter(stops[next].spine - 1, stops[next].fragment)
          return
        }
      }
    }
    const next = Math.min(spine.length - 1, Math.max(0, currentSpine + dir))
    void jumpToChapter(next, '')
  }

  function defineTocCommand() {
    if (!window.__skiff_commands) return
    const hasOutline = outline.length > 0
    const rowsFor = (arg) => {
      const q = String(arg || '').trim().toLowerCase()
      if (!hasOutline) {
        const rows = []
        for (let n = 1; n <= spine.length && rows.length < 200; n++) {
          if (q && !String(n).includes(q) && !`section ${n}`.includes(q)) continue
          rows.push({ label: `Section ${n}`, desc: '', value: String(n), kind: 'section' })
        }
        return rows
      }
      const out = []
      for (const entry of outline) {
        if (out.length >= 300) break
        if (q && !`${entry.title} ${entry.spine}`.toLowerCase().includes(q)) continue
        out.push({
          label: '　'.repeat(entry.level) + entry.title,
          desc: `section ${entry.spine}`,
          value: String(entry.index),
          kind: 'chapter',
        })
      }
      return out
    }
    window.__skiff_commands.define({
      name: 'toc',
      desc: 'jump to a chapter or section',
      placeholder: () => (hasOutline ? 'chapter title' : 'section number'),
      preview: (arg) => rowsFor(arg),
      complete: async (arg) => rowsFor(arg),
      delay: 0,
      run: (arg, item) => {
        if (item && item.kind === 'chapter') {
          const entry = outline[Number(item.value)]
          if (entry) void jumpToChapter(entry.spine - 1, entry.fragment)
          return
        }
        if (item && item.kind === 'section') {
          void jumpToChapter(Number(item.value) - 1, '')
          return
        }
        const text = String(arg || '').trim()
        if (!text) return
        if (/^\d+$/.test(text)) {
          void jumpToChapter(Number(text) - 1, '')
          return
        }
        if (hasOutline) {
          const lower = text.toLowerCase()
          const match = outline.find((entry) => entry.title.toLowerCase().includes(lower))
          if (match) void jumpToChapter(match.spine - 1, match.fragment)
        }
      },
    })
  }

  // ------------------------------ progress ------------------------------

  function computeLocator() {
    const idx = spineFromScroll()
    currentSpine = idx
    const ch = chapters[idx]
    if (!ch) return null
    const top = ch.el.offsetTop
    const frac = Math.min(1, Math.max(0, (window.scrollY - top) / Math.max(1, ch.height)))
    const max = Math.max(1, document.documentElement.scrollHeight - window.innerHeight)
    const percent = Math.min(100, Math.max(0, Math.round((window.scrollY / max) * 100)))
    return { locator: `epub:${idx + 1}:${frac.toFixed(4)}`, percent, page: idx + 1 }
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
      currentSpine = spineFromScroll()
      scheduleSave()
    })
  }

  function installObserver() {
    if (observer) observer.disconnect()
    observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue
          const index = Number(entry.target.dataset.spine) - 1
          if (Number.isFinite(index)) void ensureChapter(index)
        }
      },
      { rootMargin: '1200px 0px 1200px 0px', threshold: 0 },
    )
    for (const ch of chapters) observer.observe(ch.el)
    window.addEventListener('scroll', onScroll, { passive: true })
  }

  async function restorePosition() {
    const hashLocator = readHashLocator()
    if (hashLocator && hashLocator.startsWith('epub:')) {
      if (await jumpToLocator(hashLocator)) return
    }
    if (saved && saved.progress && saved.progress.startsWith('epub:')) {
      if (await jumpToLocator(saved.progress)) return
    }
    if (saved && saved.percent > 0) {
      await layoutUpTo(spine.length - 1)
      const max = Math.max(0, document.documentElement.scrollHeight - window.innerHeight)
      window.scrollTo({ top: (max * saved.percent) / 100, behavior: 'auto' })
      currentSpine = spineFromScroll()
      return
    }
    await ensureChapter(0)
  }

  // ------------------------------ markdown export ------------------------------

  function inlineMarkdown(node) {
    let out = ''
    for (const child of node.childNodes || []) {
      if (child.nodeType === 3) {
        out += String(child.nodeValue || '').replace(/\s+/g, ' ')
      } else if (child.nodeType === 1) {
        const tag = (child.localName || child.tagName || '').toLowerCase()
        if (tag === 'script' || tag === 'style' || tag === 'noscript' || tag === 'head') continue
        if (tag === 'br') out += '  \n'
        else if (tag === 'ul' || tag === 'ol') continue
        else if (tag === 'strong' || tag === 'b') out += '**' + inlineMarkdown(child).trim() + '**'
        else if (tag === 'em' || tag === 'i') out += '*' + inlineMarkdown(child).trim() + '*'
        else if (tag === 'code') out += '`' + String(child.textContent || '').replace(/`/g, "'") + '`'
        else if (tag === 'a') {
          const text = inlineMarkdown(child).trim()
          let href = child.getAttribute('href') || ''
          try {
            href = new URL(href, child.baseURI || location.href).href
          } catch (_) {
            href = ''
          }
          out += /^https?:/i.test(href) && text ? `[${text}](${href})` : text
        } else if (tag === 'img') {
          const alt = String(child.getAttribute('alt') || '').replace(/[[\]]/g, '').trim()
          if (alt) out += alt
        } else {
          out += inlineMarkdown(child)
        }
      }
    }
    return out
  }

  function listMarkdown(list, depth) {
    const ordered = (list.localName || '').toLowerCase() === 'ol'
    let n = parseInt(list.getAttribute('start') || '1', 10)
    if (!Number.isFinite(n)) n = 1
    const lines = []
    for (const li of Array.from(list.children || []).filter((c) => c.localName === 'li')) {
      const text = inlineMarkdown(li).replace(/\s+/g, ' ').trim()
      if (text) lines.push('  '.repeat(depth) + (ordered ? `${n++}. ` : '- ') + text)
      for (const sub of Array.from(li.children || [])) {
        if (sub.localName === 'ul' || sub.localName === 'ol') {
          const nested = listMarkdown(sub, text ? depth + 1 : depth)
          if (nested) lines.push(nested)
        }
      }
    }
    return lines.join('\n')
  }

  function blocksMarkdown(root) {
    const out = []
    let buf = ''
    const flush = () => {
      const t = buf.replace(/\s+/g, ' ').trim()
      if (t) out.push(t)
      buf = ''
    }
    const headings = { h1: 1, h2: 2, h3: 3, h4: 4, h5: 5, h6: 6 }
    function walk(node) {
      for (const child of node.childNodes || []) {
        if (child.nodeType === 3) {
          buf += String(child.nodeValue || '').replace(/\s+/g, ' ')
          continue
        }
        if (child.nodeType !== 1) continue
        const tag = (child.localName || child.tagName || '').toLowerCase()
        if (tag === 'script' || tag === 'style' || tag === 'noscript' || tag === 'head') continue
        if (tag === 'ul' || tag === 'ol') {
          flush()
          const md = listMarkdown(child, 0)
          if (md) out.push(md)
          continue
        }
        if (headings[tag]) {
          flush()
          const t = inlineMarkdown(child).replace(/\s+/g, ' ').trim()
          if (t) out.push('#'.repeat(headings[tag]) + ' ' + t)
          continue
        }
        if (tag === 'p' || tag === 'pre' || tag === 'blockquote' || tag === 'figcaption') {
          flush()
          if (tag === 'pre') {
            const t = String(child.textContent || '').replace(/\n$/, '')
            if (t.trim()) out.push('```\n' + t + '\n```')
          } else if (tag === 'blockquote') {
            const t = inlineMarkdown(child).replace(/\s+/g, ' ').trim()
            if (t) out.push('> ' + t)
          } else {
            const t = inlineMarkdown(child).replace(/\s+/g, ' ').trim()
            if (t) out.push(t)
          }
          continue
        }
        if (
          ['body', 'div', 'section', 'article', 'main', 'header', 'footer', 'aside', 'figure',
            'table', 'tbody', 'thead', 'tr', 'td', 'th', 'dl', 'dt', 'dd'].includes(tag)
        ) {
          flush()
          walk(child)
          continue
        }
        buf += inlineMarkdown(child)
      }
    }
    walk(root)
    flush()
    return out
  }

  async function epubBookMarkdown() {
    const title = bookTitle || meta.title || document.title || 'document'
    const lines = []
    for (const section of spine) {
      const text = await fetchText(section.entry, true)
      if (!text) continue
      const doc = parseMarkup(text)
      const body = doc && (doc.body || doc.documentElement)
      if (!body) continue
      const blocks = blocksMarkdown(body)
      const chapterTitle =
        outline.find((entry) => entry.spine === section.index + 1 && !entry.fragment)?.title || ''
      if (chapterTitle) {
        lines.push(`## ${chapterTitle}`)
        if (
          blocks[0] &&
          /^#/.test(blocks[0]) &&
          blocks[0].replace(/^#+\s*/, '').trim().toLowerCase() === chapterTitle.toLowerCase()
        ) {
          blocks.shift()
        }
      }
      if (blocks.length) lines.push(blocks.join('\n\n'))
    }
    const markdown = `# ${title}\n\n${lines.join('\n\n')}`.trimEnd() + '\n'
    return {
      ok: true,
      markdown,
      url: meta.url || location.href,
      title,
      filename: '{title}',
    }
  }

  window.__skiff_book_markdown = epubBookMarkdown

  // ------------------------------ commands ------------------------------

  window.__skiff_reader_info = () => ({ page: currentSpine + 1, total: spine.length })

  async function bookmarkCurrent() {
    if (!pageId) return
    currentSpine = spineFromScroll()
    const pos = computeLocator()
    if (!pos) return
    const chapter = await currentChapterPath()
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
      // The tab this runs in may have just been raised from hidden; delay the scroll a tick so the
      // layout pass for the newly visible view does not discard it.
      if (op === 'goto') {
        setTimeout(() => {
          void jumpToLocator(arg)
        }, 60)
        return
      }
    } catch (e) {
      if (window.__skiff_message) window.__skiff_message('reader: ' + (e && e.message ? e.message : e))
    }
  }

  window.addEventListener('resize', () => {
    for (const ch of chapters) {
      if (ch.loaded) measureChapter(ch)
    }
  })

  // Keep the document height right even before restore loads earlier chapters.
  defineTocCommand()
  installObserver()
  setStatus('')
  await restorePosition()
  postStatus()

  function postStatus() {
    if (!window.__skiff_reader_info) {
      window.__skiff_reader_info = () => ({ page: currentSpine + 1, total: spine.length })
    }
  }
}
