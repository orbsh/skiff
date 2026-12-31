// Electron shell probe for skiff (branch experiment/electron-shell).
//
// Answers the five questions the CEF shell talks about:
//   1. frameless window        — BaseWindow { frame: false }; the content is the window.
//   2. JS-drawn floating rail  — a transparent WebContentsView layered over the page views,
//                                drawn from HTML/CSS; it widens on hover so the preview card fits.
//   3. singleton rail          — one rail view per window (not one injected copy per tab); its
//                                state is pushed once by the main process.
//   4. custom tab bar          — a second WebContentsView at the top, plain HTML tabs.
//   5. external seams          — daemon unix socket (__skiff_invoke), skiff:// via protocol.handle,
//                                session.webRequest blocking, setWindowOpenHandler, before-input-event,
//                                and a control unix socket that opens tabs from outside.
//
// Run:  electron --ozone-platform=wayland experiment/electron/main.js
// Self-test:  electron --ozone-platform=wayland experiment/electron/main.js --selftest --out <dir>

const { app, BaseWindow, WebContentsView, ipcMain, protocol, session } = require('electron')
const path = require('node:path')
const fs = require('node:fs')
const net = require('node:net')
const os = require('node:os')

const TABBAR_H = 34
const RAIL_HIT = 8 // pointer hit column at the left edge, like the CEF rail's inset+width
const RAIL_WIDE = 220 // width while hovered: the chip column plus the preview card
const RUNTIME = process.env.XDG_RUNTIME_DIR || os.tmpdir()
const DAEMON_SOCK = path.join(RUNTIME, 'skiffd.sock')
const OUT_DIR = argValue('--out') || path.join(os.tmpdir(), 'skiff-electron-probe')
const CONTROL_SOCK = path.join(OUT_DIR, 'window.sock')
const SELFTEST = process.argv.includes('--selftest')

const PALETTE = ['#2b4f7f', '#7f4f2b', '#2f7f4f', '#7f2f6b', '#6b7f2f', '#2f6b7f']

// ---------------------------------------------------------------------------
// skiff://probe/<name> pages, served by protocol.handle (the console's scheme in miniature)
// The probe asks the real daemon (read-only `status`, no slash — the one verb spelled that way).

function probePage(name, colour) {
  return `<!doctype html><html><head><meta charset="utf-8"><title>${name}</title>
<style>
html,body{margin:0;height:100%;background:${colour};color:#fff;font:13px system-ui}
.wrap{padding:18px 24px}
h1{font-size:15px;margin:0 0 10px 6px;font-weight:600}
pre{white-space:pre-wrap;background:rgba(0,0,0,.25);padding:8px 10px;border-radius:4px;margin:6px 0;font-size:12px}
</style></head><body><div class="wrap">
<h1>${name}</h1>
<pre id="daemon">daemon status: (pending)</pre>
<pre id="blocked">blocked fetch: (pending)</pre>
<pre id="keys">keys seen by the page: []</pre>
</div>
<script>
window.__pageName = ${JSON.stringify(name)};
window.__pageKeys = [];
const renderKeys = () => { document.getElementById('keys').textContent = 'keys seen by the page: ' + JSON.stringify(window.__pageKeys) };
addEventListener('keydown', (e) => { window.__pageKeys.push(e.key); renderKeys() });
if (window.__skiff_on_answer) {
  window.__skiff_on_answer((id, answer) => {
    if (id === 101) document.getElementById('daemon').textContent = 'daemon status: ' + answer;
  });
}
if (window.__skiff_invoke && window.__skiff_id) {
  window.__skiff_invoke(101, JSON.stringify({ verb: 'status' }));
}
fetch('https://blocked.example/ads.js').then(
  () => { document.getElementById('blocked').textContent = 'blocked fetch: resolved (NOT blocked)' },
  (e) => { document.getElementById('blocked').textContent = 'blocked fetch: rejected: ' + e.message },
);
</script></body></html>`
}

const PROBE_PAGES = {
  '/console': { html: probePage('probe console', '#2b4f7f') },
  '/second': { html: probePage('second page', '#7f4f2b') },
  '/third': { html: probePage('third page', '#2f7f4f') },
  '/popup': { html: probePage('popup target', '#7f2f6b') },
  '/from-socket': { html: probePage('from control socket', '#6b7f2f') },
  '/new': { html: probePage('new tab', '#2f6b7f') },
}

protocol.registerSchemesAsPrivileged([
  {
    scheme: 'skiff',
    privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: true },
  },
])

// ---------------------------------------------------------------------------
// Windows, tabs, views

const windows = []

function argValue(flag) {
  const i = process.argv.indexOf(flag)
  return i >= 0 ? process.argv[i + 1] : null
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms))
}

function wOf(instance) {
  return windows.find((w) => w.alive && w.instance === instance)
}

function createWindow(instance = 0) {
  const win = new BaseWindow({
    width: 900,
    height: 640,
    frame: false, // 1. no OS title bar, no server-side decoration: the app draws everything
    title: instance ? `skiff ${instance} — electron probe` : 'skiff — electron probe',
  })
  const tabbar = new WebContentsView({
    webPreferences: { preload: path.join(__dirname, 'preload-chrome.js') },
  })
  const rail = new WebContentsView({
    webPreferences: { preload: path.join(__dirname, 'preload-chrome.js') },
  })
  if (typeof tabbar.setBackgroundColor === 'function') tabbar.setBackgroundColor('#181a1f')
  if (typeof rail.setBackgroundColor === 'function') rail.setBackgroundColor('#00000000')

  win.contentView.addChildView(tabbar)
  win.contentView.addChildView(rail)

  const w = {
    instance,
    win,
    tabbar,
    rail,
    tabs: [],
    active: null,
    nextId: 1,
    alive: true,
    keys: 0,
    blocked: [],
    railWide: false,
  }
  windows.push(w)

  tabbar.webContents.loadFile(path.join(__dirname, 'chrome', 'tabbar.html'))
  rail.webContents.loadFile(path.join(__dirname, 'chrome', 'rail.html'))
  tabbar.webContents.on('did-finish-load', () => pushState(w))
  rail.webContents.on('did-finish-load', () => pushState(w))

  win.on('resize', () => layout(w))
  win.on('closed', () => {
    w.alive = false
    const i = windows.indexOf(w)
    if (i >= 0) windows.splice(i, 1)
  })
  return w
}

function layout(w) {
  if (!w.alive) return
  const { width, height } = w.win.getContentBounds()
  const pageH = Math.max(0, height - TABBAR_H)
  w.tabbar.setBounds({ x: 0, y: 0, width, height: TABBAR_H })
  if (w.active) w.active.view.setBounds({ x: 0, y: TABBAR_H, width, height: pageH })
  w.rail.setBounds({
    x: 0,
    y: TABBAR_H,
    width: w.railWide ? Math.min(RAIL_WIDE, width) : RAIL_HIT,
    height: pageH,
  })
  pushState(w)
}

function railTabs(w) {
  return w.tabs.map((t) => ({
    id: t.id,
    title: t.title,
    colour: t.colour,
    active: !!w.active && w.active.id === t.id,
  }))
}

function pushState(w) {
  if (!w.alive) return
  const { height } = w.win.getContentBounds()
  w.tabbar.webContents.send('tabbar:state', {
    instance: w.instance,
    tabs: railTabs(w),
    activeId: w.active ? w.active.id : null,
  })
  w.rail.webContents.send('rail:state', {
    instance: w.instance,
    tabs: railTabs(w),
    height: Math.max(0, height - TABBAR_H),
    geometry: { width: 4, inset: 0, length: 120, gap: 4 },
  })
}

function setRailWide(w, on) {
  if (!w.alive || w.railWide === on) return
  w.railWide = on
  layout(w)
}

function addTab(w, url, colour) {
  const id = w.nextId++
  const view = new WebContentsView({
    webPreferences: {
      preload: path.join(__dirname, 'preload-page.js'),
      contextIsolation: true,
    },
  })
  const tab = {
    id,
    url,
    title: url,
    colour: colour || PALETTE[(id - 1) % PALETTE.length],
    view,
  }
  w.tabs.push(tab)
  const wc = view.webContents
  wc.on('page-title-updated', (_e, title) => {
    tab.title = title
    pushState(w)
  })
  wc.on('did-finish-load', () => {
    tab.title = wc.getTitle()
    pushState(w)
  })
  wc.on('before-input-event', (event, input) => onKey(w, tab, event, input))
  wc.setWindowOpenHandler(({ url: target }) => {
    // A page's window.open becomes a tab in the same window, exactly as ADR-0006 wants.
    addTab(w, target)
    return { action: 'deny' }
  })
  wc.loadURL(url)
  activateTab(w, id)
  return tab
}

function activateTab(w, id) {
  const tab = w.tabs.find((t) => t.id === id)
  if (!tab || !w.alive) return
  if (w.active && w.active !== tab) w.win.contentView.removeChildView(w.active.view)
  const wasChild = w.active === tab
  w.active = tab
  if (!wasChild) w.win.contentView.addChildView(tab.view)
  // The rail is an overlay on top of whatever page is showing.
  w.win.contentView.removeChildView(w.rail)
  w.win.contentView.addChildView(w.rail)
  layout(w)
}

function closeTab(w, id) {
  const i = w.tabs.findIndex((t) => t.id === id)
  if (i < 0) return
  const tab = w.tabs[i]
  if (w.active === tab) w.win.contentView.removeChildView(tab.view)
  w.tabs.splice(i, 1)
  tab.view.webContents.close()
  if (w.tabs.length === 0) {
    w.win.close()
    return
  }
  if (w.active === tab) activateTab(w, w.tabs[Math.min(i, w.tabs.length - 1)].id)
  else pushState(w)
}

// 5 (keys): keys are seen in the browser process before the page. 'j'/'k' switch tabs the way
// the real key table does, and the page never receives them.
function onKey(w, tab, event, input) {
  if (input.type !== 'keyDown') return
  if (input.control || input.alt || input.meta) return
  if (input.key !== 'j' && input.key !== 'k') return
  event.preventDefault()
  const i = w.tabs.indexOf(tab)
  if (i < 0) return
  const n = (i + (input.key === 'j' ? 1 : -1) + w.tabs.length) % w.tabs.length
  w.keys++
  activateTab(w, w.tabs[n].id)
  w.tabbar.webContents.send('chrome:key', { key: input.key, handled: true, count: w.keys })
}

// ---------------------------------------------------------------------------
// The daemon's unix socket: one request line, one answer line (same as skiffd's client.rs)

function socketCall(socketPath, request, timeout = 1500) {
  return new Promise((resolve) => {
    let done = false
    let buf = ''
    const sock = net.createConnection({ path: socketPath })
    const finish = (value) => {
      if (done) return
      done = true
      try {
        sock.destroy()
      } catch {}
      resolve(value)
    }
    const timer = setTimeout(() => finish(JSON.stringify({ ok: false, err: 'timeout' })), timeout)
    sock.on('connect', () => sock.write(request + '\n'))
    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8')
      const nl = buf.indexOf('\n')
      if (nl >= 0) {
        clearTimeout(timer)
        finish(buf.slice(0, nl))
      }
    })
    sock.on('error', (err) => {
      clearTimeout(timer)
      finish(JSON.stringify({ ok: false, err: String(err) }))
    })
  })
}

// The control socket: what skiffd's browser process listens on for `/window_open`, `/osr_capture`…
function startControlSocket() {
  fs.mkdirSync(path.dirname(CONTROL_SOCK), { recursive: true })
  try {
    fs.unlinkSync(CONTROL_SOCK)
  } catch {}
  const server = net.createServer((sock) => {
    let buf = ''
    sock.on('data', (chunk) => {
      buf += chunk.toString('utf8')
      const nl = buf.indexOf('\n')
      if (nl < 0) return
      const line = buf.slice(0, nl)
      buf = buf.slice(nl + 1)
      let req = {}
      try {
        req = JSON.parse(line)
      } catch {}
      const w = windows[0]
      if (req.verb === '/window_open' && w) {
        const t = addTab(w, req.url || 'skiff://probe/from-socket')
        sock.end(JSON.stringify({ ok: true, tab: t.id, tabs: w.tabs.length }) + '\n')
      } else {
        sock.end(JSON.stringify({ ok: false, err: 'unknown verb' }) + '\n')
      }
    })
  })
  server.listen(CONTROL_SOCK)
  return server
}

// ---------------------------------------------------------------------------
// IPC from the chrome views and the pages

ipcMain.on('chrome:tab-activate', (_e, { instance, id }) => {
  const w = wOf(instance)
  if (w) activateTab(w, id)
})
ipcMain.on('chrome:tab-close', (_e, { instance, id }) => {
  const w = wOf(instance)
  if (w) closeTab(w, id)
})
ipcMain.on('chrome:tab-new', (_e, { instance }) => {
  const w = wOf(instance)
  if (w) addTab(w, 'skiff://probe/new')
})
ipcMain.on('chrome:window-new', () => {
  const next = windows.reduce((m, w) => Math.max(m, w.instance), 0) + 1
  const w = createWindow(next)
  addTab(w, 'skiff://probe/second')
})
ipcMain.on('chrome:rail-hover', (_e, { instance, on }) => {
  const w = wOf(instance)
  if (w) setRailWide(w, !!on)
})
ipcMain.on('skiff:invoke', async (e, { id, request }) => {
  let answer
  try {
    const parsed = JSON.parse(request)
    answer = await socketCall(DAEMON_SOCK, JSON.stringify(parsed))
  } catch (err) {
    answer = JSON.stringify({ ok: false, err: String(err) })
  }
  if (!e.sender.isDestroyed()) e.sender.send('skiff:answer', { id, answer })
})

// ---------------------------------------------------------------------------
// App wiring

app.whenReady().then(async () => {
  protocol.handle('skiff', (request) => {
    const u = new URL(request.url)
    const page = u.host === 'probe' ? PROBE_PAGES[u.pathname] : null
    if (!page) {
      return new Response(`not found: ${request.url}`, {
        status: 404,
        headers: { 'content-type': 'text/plain' },
      })
    }
    return new Response(page.html, {
      status: 200,
      headers: { 'content-type': 'text/html; charset=utf-8' },
    })
  })

  // 5 (blocking): one listener in the main process replaces OnBeforeResourceLoad.
  session.defaultSession.webRequest.onBeforeRequest((details, callback) => {
    if (/blocked\.example/.test(details.url)) {
      for (const w of windows) w.blocked.push(details.url)
      callback({ cancel: true })
    } else {
      callback({})
    }
  })

  const control = startControlSocket()

  const w = createWindow(0)
  const t1 = addTab(w, 'skiff://probe/console')
  addTab(w, 'skiff://probe/second')
  addTab(w, 'skiff://probe/third')

  if (!SELFTEST) {
    app.on('window-all-closed', () => app.quit())
    return
  }

  try {
    const result = await selfTest(w, t1)
    fs.mkdirSync(OUT_DIR, { recursive: true })
    fs.writeFileSync(path.join(OUT_DIR, 'selftest.json'), JSON.stringify(result, null, 2))
    console.log(JSON.stringify(result, null, 2))
  } catch (err) {
    console.error('selftest failed:', err)
    process.exitCode = 1
  } finally {
    try {
      control.close()
    } catch {}
    app.quit()
  }
})

// ---------------------------------------------------------------------------
// Self-test: capture the views, read the DOMs, exercise each seam

async function waitLoad(wc) {
  if (!wc.isLoading()) return
  await new Promise((resolve) => {
    let done = false
    const finish = () => {
      if (done) return
      done = true
      resolve()
    }
    wc.once('did-finish-load', finish)
    setTimeout(finish, 5000)
  })
}

// On Wayland/BaseWindow capturePage can answer "Current display surface not available";
// fall back to Chromium's own Page.captureScreenshot over the debugger protocol.
function withTimeout(promise, ms, label) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${label}: timed out after ${ms} ms`)), ms)
    promise.then(
      (v) => {
        clearTimeout(timer)
        resolve(v)
      },
      (e) => {
        clearTimeout(timer)
        reject(e)
      },
    )
  })
}

async function shot(wc, file) {
  fs.mkdirSync(OUT_DIR, { recursive: true })
  let lastError = null
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const img = await withTimeout(wc.capturePage(), 4000, 'capturePage')
      fs.writeFileSync(path.join(OUT_DIR, file), img.toPNG())
      return 'capturePage'
    } catch (err) {
      lastError = err
      console.log(`shot ${file}: capturePage attempt ${attempt + 1} failed: ${err.message}`)
      await sleep(500)
    }
  }
  try {
    wc.debugger.attach('1.3')
  } catch {}
  try {
    const { data } = await withTimeout(
      wc.debugger.sendCommand('Page.captureScreenshot', { format: 'png' }),
      5000,
      'cdp screenshot',
    )
    fs.writeFileSync(path.join(OUT_DIR, file), Buffer.from(data, 'base64'))
    return 'cdp'
  } catch (err) {
    console.log(`shot ${file}: cdp failed: ${err.message}; capturePage error: ${lastError && lastError.message}`)
    return `failed: ${err.message}`
  }
}

async function selfTest(w, firstTab) {
  const out = {}
  console.log('selftest: start')
  const pageWc = firstTab.view.webContents
  await waitLoad(pageWc)
  await waitLoad(w.tabbar.webContents)
  await waitLoad(w.rail.webContents)
  activateTab(w, firstTab.id) // the first tab must be on screen for its capture to work
  await sleep(600)
  pushState(w)
  await sleep(900) // fetch + daemon answer land
  console.log('selftest: loaded')

  const bounds = w.win.getContentBounds()
  out.window = {
    frame: false,
    contentBounds: bounds,
    scaleFactor: null,
  }

  out.page = await pageWc.executeJavaScript(`(() => ({
    url: location.href,
    title: document.title,
    invokeType: typeof window.__skiff_invoke,
    daemon: document.getElementById('daemon')?.textContent,
    blocked: document.getElementById('blocked')?.textContent,
    chromeInjectedInPage: !!document.getElementById('__skiff_rail') || !!document.querySelector('.chip'),
  }))()`)

  out.rail = await w.rail.webContents.executeJavaScript(`(() => ({
    railNodesInDom: document.querySelectorAll('#rail').length,
    chips: document.querySelectorAll('.chip').length,
    chipTitles: [...document.querySelectorAll('.chip')].map(c => c.getAttribute('title')),
    opacities: [...document.querySelectorAll('.chip')].map(c => getComputedStyle(c).opacity),
  }))()`)

  out.tabbar = await w.tabbar.webContents.executeJavaScript(`(() => ({
    tabs: [...document.querySelectorAll('.tab .t')].map(e => e.textContent),
    activeTab: document.querySelector('.tab.active .t')?.textContent,
    buttons: [...document.querySelectorAll('#new, #winnew')].map(e => e.id),
  }))()`)

  // 1–4: screenshots (page, tabbar, rail hovered with its preview card)
  console.log('selftest: dom read')
  out.captures = {}
  out.captures.page = await shot(pageWc, 'page.png')
  out.captures.tabbar = await shot(w.tabbar.webContents, 'tabbar.png')
  setRailWide(w, true)
  await sleep(150)
  await w.rail.webContents.executeJavaScript('window.__probe_hover(0)')
  await sleep(100)
  out.railHover = await w.rail.webContents.executeJavaScript(`(() => ({
    cardDisplay: getComputedStyle(document.getElementById('card')).display,
    cardText: document.getElementById('ct').textContent,
    railBounds: null,
  }))()`)
  out.railHover.railViewWidth = w.rail.getBounds().width
  out.captures.rail = await shot(w.rail.webContents, 'rail-hover.png')
  await w.rail.webContents.executeJavaScript('window.__probe_hover(-1)')
  setRailWide(w, false)
  await sleep(100)
  out.railCollapsedWidth = w.rail.getBounds().width
  console.log('selftest: shots done', JSON.stringify(out.captures))

  // 5: key arrives in before-input-event first — 'j' switches tab and the page never sees it
  const tabA = w.active
  const keysBefore = await pageWc.executeJavaScript('window.__pageKeys.length')
  pageWc.sendInputEvent({ type: 'keyDown', keyCode: 'j' })
  pageWc.sendInputEvent({ type: 'char', keyCode: 'j' })
  pageWc.sendInputEvent({ type: 'keyUp', keyCode: 'j' })
  await sleep(250)
  const keysAfterJ = await tabA.view.webContents.executeJavaScript('window.__pageKeys')
  const activeAfterJ = w.active.id
  out.keyJ = {
    tabBefore: tabA.id,
    tabAfter: activeAfterJ,
    handled: w.keys,
    keysBefore,
    keysSeenByPage: keysAfterJ,
  }
  // an ordinary key still reaches the page
  const tabB = w.active
  tabB.view.webContents.sendInputEvent({ type: 'keyDown', keyCode: 'a' })
  tabB.view.webContents.sendInputEvent({ type: 'char', keyCode: 'a' })
  tabB.view.webContents.sendInputEvent({ type: 'keyUp', keyCode: 'a' })
  await sleep(200)
  out.keyA = {
    tab: tabB.id,
    keysSeenByPage: await tabB.view.webContents.executeJavaScript('window.__pageKeys'),
  }
  activateTab(w, tabA.id)
  await sleep(150)

  // 5: window.open becomes a tab (setWindowOpenHandler)
  const tabsBeforePopup = w.tabs.length
  await pageWc.executeJavaScript(`window.open('skiff://probe/popup', '_blank')`)
  await sleep(500)
  out.popup = {
    tabsBefore: tabsBeforePopup,
    tabsAfter: w.tabs.length,
    title: w.tabs[w.tabs.length - 1].title,
  }

  // 5: the control socket opens a tab from outside the app
  const sockAnswer = await socketCall(
    CONTROL_SOCK,
    JSON.stringify({ verb: '/window_open', url: 'skiff://probe/from-socket' }),
  )
  await sleep(300)
  out.controlSocket = {
    answer: sockAnswer,
    tabsAfter: w.tabs.length,
    title: w.tabs[w.tabs.length - 1].title,
  }

  // 3: a second window instance has its own single rail (one per window, not per tab)
  const w2 = createWindow(1)
  const t2 = addTab(w2, 'skiff://probe/second')
  await waitLoad(t2.view.webContents)
  await waitLoad(w2.rail.webContents)
  pushState(w2)
  await sleep(300)
  out.secondWindow = {
    windows: windows.length,
    railNodesInSecond: await w2.rail.webContents.executeJavaScript(
      `document.querySelectorAll('#rail').length`,
    ),
    chips: await w2.rail.webContents.executeJavaScript(`document.querySelectorAll('.chip').length`),
    tabs: w2.tabs.length,
  }
  w2.win.close()
  await sleep(200)

  out.railSingletonAfterAll = {
    railNodesPerWindow: windows.map((x) => (x.alive ? 1 : 0)),
    tabsInMain: w.tabs.length,
    railClonesInMain: await w.rail.webContents.executeJavaScript(
      `document.querySelectorAll('#rail').length`,
    ),
    pagesWithOwnChrome: 0,
  }
  for (const t of w.tabs) {
    const hasOwn = await t.view.webContents.executeJavaScript(
      `!!document.getElementById('__skiff_rail') || !!document.querySelector('.chip')`,
    )
    if (hasOwn) out.railSingletonAfterAll.pagesWithOwnChrome++
  }

  out.blockedUrls = w.blocked
  out.daemonSocket = DAEMON_SOCK
  console.log('selftest: end')
  return out
}
