// The feed page shell (ADR-0013): left list of entries, right preview of the selected entry.
// Entries are feed content, not page rows; Open asks the browser process for a new page, and that
// opened page becomes the feed's child row through the ordinary opener path.

const params = new URLSearchParams(location.search)
const pageId = Number(params.get('page') || 0)

const titleEl = document.getElementById('feed-title')
const siteEl = document.getElementById('feed-site')
const listEl = document.getElementById('feed-list')
const previewEl = document.getElementById('feed-preview')
const refreshBtn = document.getElementById('feed-refresh')
const statusEl = document.getElementById('feed-status')

let entries = []
let selected = 0
let feed = null

function ask(verb, body = {}) {
  if (window.__skiff_request) return window.__skiff_request(JSON.stringify({ verb, ...body }))
  return Promise.resolve({ ok: false, err: 'no channel' })
}

function formatDate(value) {
  if (!value) return ''
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value.trim()
  return date.toLocaleString()
}

function showStatus(text, error = false) {
  if (!statusEl) return
  statusEl.textContent = text || ''
  statusEl.className = error ? 'error' : ''
}

function sanitizeHtml(raw) {
  const doc = new DOMParser().parseFromString(raw, 'text/html')
  const allowed = new Set([
    'p', 'br', 'hr', 'div', 'span', 'ul', 'ol', 'li', 'dl', 'dt', 'dd',
    'strong', 'b', 'em', 'i', 'u', 's', 'small', 'sub', 'sup', 'code', 'pre',
    'blockquote', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'a', 'img', 'figure',
    'figcaption', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'article', 'section',
  ])
  const drop = new Set([
    'script', 'style', 'iframe', 'object', 'embed', 'form', 'input', 'button',
    'select', 'textarea', 'link', 'meta', 'base', 'svg', 'canvas', 'video', 'audio',
  ])
  const walk = (node) => {
    for (const child of Array.from(node.childNodes)) {
      if (child.nodeType === Node.COMMENT_NODE) {
        child.remove()
        continue
      }
      if (child.nodeType !== Node.ELEMENT_NODE) continue
      const tag = child.tagName.toLowerCase()
      if (drop.has(tag)) {
        child.remove()
        continue
      }
      if (!allowed.has(tag)) {
        child.replaceWith(...Array.from(child.childNodes))
        continue
      }
      for (const attr of Array.from(child.attributes)) {
        const name = attr.name.toLowerCase()
        const value = attr.value.trim()
        if (name.startsWith('on') || name === 'style' || name === 'srcset') {
          child.removeAttribute(attr.name)
        } else if (name === 'href' || name === 'src') {
          if (!/^(https?:|mailto:|data:image\/)/i.test(value)) {
            child.removeAttribute(attr.name)
          }
        } else if (name !== 'alt' && name !== 'title' && name !== 'colspan' && name !== 'rowspan') {
          child.removeAttribute(attr.name)
        }
      }
      if (tag === 'a') {
        const href = child.getAttribute('href')
        child.removeAttribute('href')
        if (href) child.setAttribute('data-href', href)
      }
      walk(child)
    }
  }
  walk(doc.body)
  return doc.body.innerHTML
}

function openEntry(url) {
  if (!url) return
  void ask('/tab_open', { url })
}

function renderPreview() {
  const entry = entries[selected]
  previewEl.replaceChildren()
  if (!entry) {
    const empty = document.createElement('div')
    empty.id = 'preview-empty'
    empty.textContent = entries.length ? 'Select an entry' : 'This feed has no entries.'
    previewEl.appendChild(empty)
    return
  }
  const head = document.createElement('div')
  head.className = 'preview-head'
  const title = document.createElement('h1')
  title.textContent = entry.title || entry.link || '(untitled entry)'
  const open = document.createElement('button')
  open.type = 'button'
  open.className = 'preview-open'
  open.textContent = 'Open in new page'
  open.addEventListener('click', () => openEntry(entry.link))
  head.append(title, open)
  previewEl.appendChild(head)

  const meta = document.createElement('div')
  meta.className = 'preview-meta'
  const parts = []
  if (entry.published) parts.push(formatDate(entry.published))
  if (entry.link) parts.push(entry.link)
  meta.textContent = parts.join(' · ')
  previewEl.appendChild(meta)

  const body = document.createElement('div')
  body.className = 'preview-body'
  const raw = (entry.content || entry.summary || '').trim()
  const looksHtml = /<[a-z][^>]*>/i.test(raw)
  if (looksHtml) {
    body.innerHTML = sanitizeHtml(raw)
  } else {
    body.classList.add('plain')
    body.textContent = raw || 'No summary in this feed. Open it in a new page to read the entry.'
  }
  body.addEventListener('click', (event) => {
    const link = event.target && event.target.closest ? event.target.closest('a[data-href]') : null
    if (!link) return
    event.preventDefault()
    const href = link.getAttribute('data-href')
    if (href) openEntry(href)
  })
  previewEl.appendChild(body)
}

function renderList() {
  listEl.replaceChildren()
  entries.forEach((entry, index) => {
    const button = document.createElement('button')
    button.type = 'button'
    button.className = 'entry' + (index === selected ? ' selected' : '')
    button.dataset.index = String(index)
    const title = document.createElement('span')
    title.className = 'entry-title'
    title.textContent = entry.title || entry.link || '(untitled entry)'
    button.appendChild(title)
    const date = formatDate(entry.published)
    if (date) {
      const stamp = document.createElement('span')
      stamp.className = 'entry-date'
      stamp.textContent = date
      button.appendChild(stamp)
    }
    button.addEventListener('click', () => {
      selected = index
      renderList()
      renderPreview()
    })
    button.addEventListener('dblclick', () => openEntry(entry.link))
    listEl.appendChild(button)
  })
}

function render() {
  if (!feed) return
  titleEl.textContent = feed.title || 'feed'
  document.title = feed.title || 'feed'
  siteEl.textContent = feed.site_url || feed.url || ''
  if (feed.last_error) showStatus('last fetch failed: ' + feed.last_error, true)
  else if (feed.fetched_at) showStatus('updated ' + formatDate(new Date(feed.fetched_at).toISOString()))
  else showStatus('')
  if (selected >= entries.length) selected = 0
  renderList()
  renderPreview()
}

async function load(showLoading = true) {
  if (!pageId) {
    showStatus('feed page id missing', true)
    return
  }
  if (showLoading) showStatus('loading…')
  const answer = await ask('/feed_view', { page_id: pageId })
  if (!answer || !answer.ok) {
    showStatus((answer && answer.err) || 'cannot read this feed', true)
    return
  }
  feed = answer
  entries = Array.isArray(answer.entries) ? answer.entries : []
  if (selected >= entries.length) selected = 0
  render()
}

refreshBtn.addEventListener('click', async () => {
  refreshBtn.disabled = true
  showStatus('refreshing…')
  try {
    const answer = await ask('/feed_refresh', { page_id: pageId })
    if (!answer || !answer.ok) {
      showStatus('refresh failed: ' + ((answer && answer.err) || 'no answer'), true)
      return
    }
    await load(false)
  } finally {
    refreshBtn.disabled = false
  }
})

void load()
