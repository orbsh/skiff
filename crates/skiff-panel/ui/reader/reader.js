// The document reader page (ADR-0012, phase 1 PDF).
//
// The tab loads `skiff://reader/?doc=<id>`; the browser process serves this shell and the document
// bytes (`/doc/<id>/file`). Everything visible inside the page is either our own markup, an
// off-screen pdf.js canvas with a text layer over it, or the chrome skiff injects into every page.
// The page row's identity stays the document address: `document.title` is the book title and the
// reader only asks the daemon for its own row (`/page_self`) to persist progress.

const params = new URLSearchParams(location.search)
const docId = params.get('doc') || ''
const root = document.getElementById('reader-root')
const statusEl = document.getElementById('reader-status')

let bookTitle = ''
let pdf = null
let readerMeta = null
let pdfjs = null
let pages = [] // { el, num, w, h, rendered, rendering }
let outline = [] // flat entries { title, level, page, parent, path, entry }
let zoom = 1
let pageId = 0
let progressPageId = 0
let lastSaved = ''
let saveTimer = 0
let layoutWidth = 0
let getDocumentTask = null
let currentPageNo = 1

function setStatus(text, error = false) {
  if (!statusEl) return
  statusEl.textContent = text
  statusEl.className = error ? 'error' : ''
  statusEl.style.display = text ? '' : 'none'
}

function ask(verb, body = {}) {
  if (window.__skiff_request) return window.__skiff_request(JSON.stringify({ verb, ...body }))
  return Promise.resolve({ ok: false, err: 'no channel' })
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms))
}

async function resolvePageId() {
  if (typeof window.__skiff_on_answer !== 'function') return 0
  let zero = 0
  for (let i = 0; i < 25; i++) {
    const self = await ask('/page_self')
    if (self && self.ok) {
      if (self.page_id) return self.page_id
      zero += 1
      if (zero >= 3) return 0
    }
    await sleep(120)
  }
  return 0
}

function postStatus() {
  if (!window.__skiff_reader_info) window.__skiff_reader_info = () => ({ page: currentPageNo, total: pages.length })
}

/// Apply `reader { }` config values to the shell's CSS variables and initial zoom. Returns the
/// values another backend (EPUB) should also apply inside its chapter documents.
function applyReaderConfig(config) {
  const theme =
    config.readerTheme === 'dark' || config.readerTheme === 'light'
      ? config.readerTheme
      : window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches
        ? 'dark'
        : 'light'
  document.documentElement.dataset.theme = theme
  const lineWidth = Math.min(2000, Math.max(320, Number(config.readerLineWidth) || 760))
  document.documentElement.style.setProperty('--reader-line-width', lineWidth + 'px')
  const fontSize = Math.min(32, Math.max(10, Number(config.readerFontSize) || 16))
  document.documentElement.style.setProperty('--reader-font-size', fontSize + 'px')
  const initialZoom = Math.min(4, Math.max(0.25, Number(config.readerZoom) || 1))
  zoom = initialZoom
  const uiLanguage = config.uiLanguage === 'zh' ? 'zh' : 'en'
  document.documentElement.lang = uiLanguage === 'zh' ? 'zh-CN' : 'en'
  return { fontSize, lineWidth, zoom: initialZoom, theme, uiLanguage }
}

// ------------------------------ loading ------------------------------

async function boot() {
  if (!docId) {
    setStatus('missing document id', true)
    return
  }
  let meta
  try {
    meta = await (await fetch(`/doc/${docId}/meta`)).json()
  } catch (e) {
    setStatus('cannot read document metadata: ' + (e && e.message ? e.message : e), true)
    return
  }
  if (meta.kind !== 'pdf' && meta.kind !== 'epub' && meta.kind !== 'md') {
    setStatus(`unsupported document type ${meta.kind || '?'}`, true)
    document.title = meta.title || meta.url || 'reader'
    return
  }
  readerMeta = meta
  document.title = meta.title || 'reader'
  bookTitle = meta.title || ''

  // Remote documents are fetched in the browser process (CEF URLRequest) at open time; show the
  // fetch as a status line while it runs and retry briefly if it failed.
  let waited = 0
  while (meta.state === 'loading' && waited < 60000) {
    setStatus('fetching document…')
    await sleep(250)
    waited += 250
    try {
      meta = await (await fetch(`/doc/${docId}/meta`)).json()
    } catch (_) {}
  }
  if (meta.state === 'failed' || meta.state === 'missing') {
    setStatus(meta.state === 'missing' ? 'document not found' : 'could not fetch document', true)
    return
  }

  setStatus('opening…')
  pageId = await resolvePageId()

  let saved = null
  if (pageId) {
    const got = await ask('/page_get', { page_id: pageId })
    if (got && got.page) {
      saved = got.page
      // Reading position lives on the book's root row (one book, one position); the pane's view
      // row only carries it when the row has no document parent.
      progressPageId = got.page.parent_id || pageId
      if (progressPageId !== pageId) {
        const root = await ask('/page_get', { page_id: progressPageId })
        if (root && root.page) saved = { ...saved, ...root.page }
      }
    }
  }

  let readerConfig = {}
  try {
    const answer = await ask('/config')
    if (answer && answer.config) readerConfig = answer.config
  } catch (_) {}
  const readerSettings = applyReaderConfig(readerConfig)

  if (meta.kind === 'md') {
    try {
      const { bootMd } = await import('/md.js')
      await bootMd({
        docId,
        meta,
        pageId,
        progressPageId,
        saved,
        root,
        setStatus,
        ask,
        sleep,
        config: readerSettings,
      })
    } catch (e) {
      setStatus('markdown reader failed: ' + (e && e.message ? e.message : e), true)
    }
    return
  }

  if (meta.kind === 'epub') {
    try {
      const { bootEpub } = await import('/epub.js')
      await bootEpub({
        docId,
        meta,
        pageId,
        progressPageId,
        saved,
        root,
        setStatus,
        ask,
        sleep,
        config: readerSettings,
      })
    } catch (e) {
      setStatus('epub reader failed: ' + (e && e.message ? e.message : e), true)
    }
    return
  }

  try {
    pdfjs = await import('/pdf.mjs')
  } catch (e) {
    setStatus('pdf.js failed to load: ' + (e && e.message ? e.message : e), true)
    return
  }
  pdfjs.GlobalWorkerOptions.workerSrc = '/pdf.worker.mjs'

  try {
    const source = await openPdfSource()
    getDocumentTask = pdfjs.getDocument({
      ...source,
      cMapUrl: '/cmaps/',
      cMapPacked: true,
      standardFontDataUrl: '/standard_fonts/',
      wasmUrl: '/wasm/',
      iccUrl: '/iccs/',
    })
    getDocumentTask.onPassword = async (updatePassword) => {
      // A protected document asks once; failing to type a password opens an empty book, which is
      // the reader's refusal. `prompt` is the simplest question available inside a plain page.
      let value = ''
      try {
        value = window.prompt('password for this document') || ''
      } catch (_) {}
      updatePassword(value)
    }
    pdf = await getDocumentTask.promise
  } catch (e) {
    setStatus('cannot open document: ' + (e && e.message ? e.message : e), true)
    return
  }

  try {
    const info = await pdf.getMetadata()
    const title = info && info.info && info.info.Title ? String(info.info.Title).trim() : ''
    if (title) {
      bookTitle = title
      document.title = title
    }
  } catch (_) {}

  await buildPages()
  await buildOutline()
  installObserver()
  setStatus('')
  restoreProgress(saved)
  postStatus()
}

/// The book as markdown for `m` (markdown.js calls this on the reader host instead of walking
/// the shell DOM). PDF text comes from every page's text content, one row per visual line.
async function pdfBookMarkdown() {
  if (!pdf) return { ok: false, err: 'document is not loaded' }
  const pagesText = []
  for (let n = 1; n <= pdf.numPages; n++) {
    let content
    try {
      const page = await pdf.getPage(n)
      content = await page.getTextContent()
    } catch (_) {
      continue
    }
    const rows = []
    for (const item of content.items || []) {
      if (!item || typeof item.str !== 'string' || !item.str.trim()) continue
      const transform = item.transform || [1, 0, 0, 1, 0, 0]
      const x = Number(transform[4]) || 0
      const y = Number(transform[5]) || 0
      let row = rows.find((r) => Math.abs(r.y - y) <= 2)
      if (!row) {
        row = { y, items: [] }
        rows.push(row)
      }
      row.items.push({ x, text: item.str })
    }
    rows.sort((a, b) => b.y - a.y)
    const text = rows
      .map((row) =>
        row.items
          .sort((a, b) => a.x - b.x)
          .map((i) => i.text)
          .join(' ')
          .replace(/\s+/g, ' ')
          .trim(),
      )
      .filter(Boolean)
      .join('\n')
    if (text) pagesText.push(text)
  }
  const title = bookTitle || (readerMeta && readerMeta.title) || document.title || 'document'
  const body = pagesText.join('\n\n')
  const markdown = `# ${title}\n\n${body}`.trimEnd() + '\n'
  return {
    ok: true,
    markdown,
    url: (readerMeta && readerMeta.url) || location.href,
    title,
    filename: '{title}',
  }
}

window.__skiff_book_markdown = pdfBookMarkdown

/// Open the document with explicit Range requests. PDF.js disables range transport for non-http
/// schemes, so a skiff:// file URL would always be fetched whole; the transport below asks for
/// 64 KiB chunks and works for local files and remote URLs (the browser process turns each chunk
/// into a disk range or a CEF Range request).
async function openPdfSource() {
  const url = `/doc/${docId}/file`
  // Query chunks instead of a Range header: a custom-scheme 206 with a non-zero start is cancelled
  // by Chromium's fetch before response headers reach the page; a 200 chunk with X-Skiff-Total is
  // what the reader's own transport follows.
  const first = await fetch(`${url}?range=0-65535`)
  if (!first.ok) {
    throw new Error(`document request answered HTTP ${first.status}`)
  }
  const initial = new Uint8Array(await first.arrayBuffer())
  const totalHeader = first.headers.get('X-Skiff-Total') || ''
  const total = Number(totalHeader)
  if (!Number.isFinite(total) || total <= 0 || initial.length >= total) {
    return { data: initial }
  }
  const transport = new pdfjs.PDFDataRangeTransport(total, initial, true)
  transport.requestDataRange = (begin, end) => {
    fetch(`${url}?range=${begin}-${end - 1}`)
      .then((res) => {
        if (!res.ok) throw new Error(`range HTTP ${res.status}`)
        return res.arrayBuffer()
      })
      .then((buffer) => transport.onDataRange(begin, new Uint8Array(buffer)))
      .catch((e) => {
        setStatus('range read failed: ' + (e && e.message ? e.message : e), true)
        try {
          transport.onDataRange(begin, new Uint8Array(0))
        } catch (_) {}
      })
  }
  return { range: transport, rangeChunkSize: 65536 }
}

function pageCount() {
  return pdf ? pdf.numPages : 0
}

async function buildPages() {
  const count = pageCount()
  const dims = []
  for (let n = 1; n <= count; n++) {
    let vp
    try {
      const page = await pdf.getPage(n)
      vp = page.getViewport({ scale: 1 })
    } catch (_) {
      vp = { width: 595, height: 842 }
    }
    dims.push({ w: vp.width, h: vp.height })
  }
  root.querySelectorAll('.pdf-page').forEach((el) => el.remove())
  pages = dims.map((d, i) => {
    const el = document.createElement('div')
    el.className = 'pdf-page'
    el.dataset.page = String(i + 1)
    el.dataset.w = String(d.w)
    el.dataset.h = String(d.h)
    root.appendChild(el)
    return { el, num: i + 1, w: d.w, h: d.h, rendered: false, rendering: false }
  })
  layout()
}

function layout() {
  const style = getComputedStyle(root)
  const side = parseFloat(style.paddingLeft || '0') + parseFloat(style.paddingRight || '0')
  const avail = Math.max(200, root.clientWidth - side)
  layoutWidth = avail
  for (const p of pages) {
    const width = Math.max(80, avail * zoom)
    const height = width * (p.h / p.w)
    p.width = width
    p.height = height
    p.el.style.width = width + 'px'
    p.el.style.height = height + 'px'
  }
}

function releaseAll() {
  for (const p of pages) releasePage(p)
}

function releasePage(p) {
  if (!p.rendered && !p.rendering) return
  p.rendered = false
  p.rendering = false
  p.el.replaceChildren()
}

function installObserver() {
  if (window.__readerObserver) window.__readerObserver.disconnect()
  window.__readerObserver = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const n = Number(entry.target.dataset.page)
        const p = pages[n - 1]
        if (!p) continue
        if (entry.isIntersecting) renderPage(p)
      }
    },
    { rootMargin: '900px 0px 900px 0px', threshold: 0 },
  )
  for (const p of pages) window.__readerObserver.observe(p.el)
  window.addEventListener('scroll', onScroll, { passive: true })
}

let scrollScheduled = false
function onScroll() {
  if (scrollScheduled) return
  scrollScheduled = true
  requestAnimationFrame(() => {
    scrollScheduled = false
    releaseFar()
    scheduleSave()
  })
}

function releaseFar() {
  const y = window.scrollY
  const vh = window.innerHeight
  for (const p of pages) {
    if (!p.rendered) continue
    const top = p.el.offsetTop
    const bottom = top + p.height
    if (bottom < y - vh * 2 || top > y + vh * 3) releasePage(p)
  }
}

async function renderPage(p) {
  if (p.rendered || p.rendering) return
  p.rendering = true
  try {
    const page = await pdf.getPage(p.num)
    const dpr = window.devicePixelRatio || 1
    const scale = p.width / p.w
    const viewport = page.getViewport({ scale })
    const canvas = document.createElement('canvas')
    canvas.width = Math.max(1, Math.floor(viewport.width * dpr))
    canvas.height = Math.max(1, Math.floor(viewport.height * dpr))
    canvas.style.width = p.width + 'px'
    canvas.style.height = p.height + 'px'
    const ctx = canvas.getContext('2d', { alpha: false })
    const textLayer = document.createElement('div')
    textLayer.className = 'textLayer'
    p.el.replaceChildren(canvas, textLayer)
    const task = page.render({
      canvasContext: ctx,
      viewport,
      transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
      background: '#ffffff',
    })
    await task.promise
    try {
      textLayer.style.setProperty('--scale-factor', String(scale))
      textLayer.style.setProperty('--user-unit', '1')
      textLayer.style.setProperty('--total-scale-factor', String(scale))
      const layer = new pdfjs.TextLayer({
        textContentSource: page.streamTextContent(),
        container: textLayer,
        viewport,
      })
      await layer.render()
    } catch (_) {}
    p.rendered = true
  } catch (e) {
    if (!p.el.firstChild) {
      // A page failing to render should not stop the rest; leave its placeholder height.
      p.el.dataset.error = String(e && e.message ? e.message : e)
    }
  } finally {
    p.rendering = false
    releaseFar()
  }
}

// ------------------------------ outline / chapters ------------------------------

async function resolveDest(dest) {
  try {
    let target = dest
    if (typeof dest === 'string') target = await pdf.getDestination(dest)
    if (!Array.isArray(target) || !target.length) return 0
    const first = target[0]
    if (typeof first === 'number') return first + 1
    if (first) {
      const idx = await pdf.getPageIndex(first)
      return idx + 1
    }
  } catch (_) {}
  return 0
}

async function buildOutline() {
  outline = []
  let raw = null
  try {
    raw = await pdf.getOutline()
  } catch (_) {}
  if (!raw || !raw.length) {
    outline = []
    defineTocCommand()
    return
  }
  async function walk(items, level, parent, parentPath) {
    for (const item of items) {
      const page = item.dest ? await resolveDest(item.dest) : 0
      const path = parentPath.concat([item.title || 'untitled'])
      const index = outline.length
      const entry = { title: item.title || 'untitled', level, page, parent, path, index }
      outline.push(entry)
      if (item.items && item.items.length) await walk(item.items, level + 1, index, path)
    }
  }
  await walk(raw, 0, -1, [])
  defineTocCommand()
}

function defineTocCommand() {
  if (!window.__skiff_commands) return
  const hasOutline = outline.length > 0
  const rowsFor = (arg) => {
    const q = String(arg || '').trim().toLowerCase()
    if (!hasOutline) {
      const total = pageCount()
      const rows = []
      const nums = []
      if (/^\d+$/.test(q)) nums.push(Math.min(total, Math.max(1, Number(q))))
      else {
        for (let n = 1; n <= total && rows.length < 60; n++) {
          if (!q || String(n) === q || `page ${n}`.includes(q)) nums.push(n)
        }
      }
      for (const n of nums) rows.push({ label: `Page ${n}`, desc: '', value: String(n), kind: 'page' })
      return rows
    }
    const out = []
    for (const e of outline) {
      if (out.length >= 300) break
      if (q && !`${e.title} ${e.page}`.toLowerCase().includes(q)) continue
      out.push({
        label: '　'.repeat(e.level) + e.title,
        desc: e.page ? `page ${e.page}` : '',
        value: String(e.index),
        kind: 'chapter',
      })
    }
    return out
  }
  window.__skiff_commands.define({
    name: 'toc',
    desc: 'jump to a chapter or page',
    placeholder: () => (hasOutline ? 'chapter title' : 'page number'),
    preview: (arg) => rowsFor(arg),
    complete: async (arg) => rowsFor(arg),
    delay: 0,
    run: (arg, item) => {
      if (item && item.kind === 'chapter') {
        const e = outline[Number(item.value)]
        if (e) jumpToPage(e.page || 1)
        return
      }
      if (item && item.kind === 'page') {
        jumpToPage(Number(item.value))
        return
      }
      const text = String(arg || '').trim()
      if (!text) return
      if (/^\d+$/.test(text)) {
        jumpToPage(Number(text))
        return
      }
      if (hasOutline) {
        const match = outline.find((e) => e.title.toLowerCase().includes(text.toLowerCase()))
        if (match) jumpToPage(match.page || 1)
      }
    },
  })
}

function currentPageFromScroll() {
  const y = window.scrollY + 4
  let found = 1
  for (const p of pages) {
    if (p.el.offsetTop <= y) found = p.num
    else break
  }
  return found
}

function jumpToPage(n) {
  const p = pages[Math.min(pages.length, Math.max(1, n)) - 1]
  if (!p) return
  window.scrollTo({ top: p.el.offsetTop, behavior: 'auto' })
  currentPageNo = p.num
}

function currentChapterIndex() {
  if (!outline.length) return -1
  const page = currentPageFromScroll()
  let idx = -1
  for (let i = 0; i < outline.length; i++) {
    if (outline[i].page && outline[i].page <= page) idx = i
  }
  return idx
}

function stepChapter(dir) {
  if (!outline.length) {
    jumpToPage(currentPageFromScroll() + dir)
    return
  }
  const pagesWithDest = outline
    .map((e, i) => ({ i, page: e.page, level: e.level }))
    .filter((e) => e.page > 0)
  if (!pagesWithDest.length) {
    jumpToPage(currentPageFromScroll() + dir)
    return
  }
  const curPage = currentPageFromScroll()
  // Entries sharing a page are one stop on the chapter walk.
  let stop = -1
  const stops = []
  for (const e of pagesWithDest) {
    if (!stops.length || stops[stops.length - 1].page !== e.page) stops.push(e)
    if (e.page <= curPage) stop = stops.length - 1
  }
  const next = Math.min(stops.length - 1, Math.max(0, stop + dir))
  if (stops[next]) jumpToPage(stops[next].page)
}

function currentChapterPath() {
  const idx = currentChapterIndex()
  if (idx < 0) return { title: `Page ${currentPageFromScroll()}`, path: [`Page ${currentPageFromScroll()}`] }
  return { title: outline[idx].title, path: outline[idx].path }
}

// ------------------------------ progress ------------------------------

function computeLocator() {
  const y = window.scrollY
  let p = pages[0]
  for (const cand of pages) {
    if (cand.el.offsetTop <= y + 4) p = cand
    else break
  }
  if (!p) return null
  const top = p.el.offsetTop
  const frac = Math.min(1, Math.max(0, (y - top) / Math.max(1, p.height)))
  const max = Math.max(1, document.documentElement.scrollHeight - window.innerHeight)
  const percent = Math.min(100, Math.max(0, Math.round((y / max) * 100)))
  return { locator: `pdf:${p.num}:${frac.toFixed(4)}`, percent, page: p.num }
}

function scheduleSave() {
  if (!progressPageId && !pageId) return
  if (saveTimer) clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    saveTimer = 0
    const pos = computeLocator()
    if (!pos) return
    currentPageNo = pos.page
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

function scrollToLocator(locator) {
  if (!locator || !locator.startsWith('pdf:')) return false
  const parts = locator.split(':')
  const page = Math.max(1, Math.min(pages.length, Number(parts[1]) || 1))
  const frac = Math.min(1, Math.max(0, Number(parts[2]) || 0))
  const p = pages[page - 1]
  if (!p) return false
  window.scrollTo({ top: p.el.offsetTop + frac * p.height, behavior: 'auto' })
  currentPageNo = page
  return true
}

function hashLocator() {
  const hash = location.hash || ''
  const m = hash.match(/^#skiff=([^&]+)/)
  if (!m) return ''
  try {
    return decodeURIComponent(m[1])
  } catch (_) {
    return m[1]
  }
}

function restoreProgress(saved) {
  window.requestAnimationFrame(() => {
    const target = hashLocator()
    if (target && scrollToLocator(target)) {
      // The hash names a bookmark/chapter row the reader opened; do not overwrite it with the
      // previous position.
    } else if (saved && saved.progress && saved.progress.startsWith('pdf:')) {
      scrollToLocator(saved.progress)
    } else if (saved && saved.percent) {
      const max = Math.max(0, document.documentElement.scrollHeight - window.innerHeight)
      window.scrollTo({ top: (max * saved.percent) / 100, behavior: 'auto' })
    }
    // The observers may not have fired for the restored viewport yet.
    for (const p of pages) {
      const top = p.el.offsetTop
      if (top < window.scrollY + window.innerHeight + 900 && top + p.height > window.scrollY - 900) {
        renderPage(p)
      }
    }
  })
}

// ------------------------------ zoom / keys ------------------------------

function setZoom(next) {
  const clamped = Math.min(6, Math.max(0.25, next))
  if (clamped === zoom) return
  const pos = computeLocator()
  zoom = clamped
  releaseAll()
  layout()
  if (pos) {
    const p = pages[pos.page - 1]
    if (p) {
      const parts = pos.locator.split(':')
      const frac = Number(parts[2]) || 0
      window.scrollTo({ top: p.el.offsetTop + frac * p.height, behavior: 'auto' })
    }
  }
  const vh = window.innerHeight
  for (const p of pages) {
    const top = p.el.offsetTop
    if (top < window.scrollY + vh + 900 && top + p.height > window.scrollY - 900) renderPage(p)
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
    // A chapter row raises a possibly hidden tab first; give the tab's layout a tick to settle
    // before scrolling it, or the scroll is lost when the view is laid out again.
    if (op === 'goto') {
      setTimeout(() => scrollToLocator(arg), 60)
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
  const ch = currentChapterPath()
  const answer = await ask('/bookmark', {
    page_id: pageId,
    title: ch.title,
    path: ch.path,
    locator: pos.locator,
    percent: pos.percent,
  })
  if (window.__skiff_message) {
    if (answer && answer.ok) window.__skiff_message('bookmarked ' + ch.title)
    else window.__skiff_message('bookmark failed: ' + ((answer && answer.err) || 'no answer'))
  }
}

window.addEventListener('resize', () => {
  if (!pdf) return
  const pos = computeLocator()
  releaseAll()
  layout()
  if (pos) {
    const p = pages[pos.page - 1]
    if (p) {
      const frac = Number(pos.locator.split(':')[2]) || 0
      window.scrollTo({ top: p.el.offsetTop + frac * p.height, behavior: 'auto' })
    }
  }
  for (const p of pages) {
    const top = p.el.offsetTop
    if (top < window.scrollY + innerHeight + 900 && top + p.height > window.scrollY - 900) renderPage(p)
  }
})

boot()
