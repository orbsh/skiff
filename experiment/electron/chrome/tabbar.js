// The custom tab bar: plain HTML tabs drawn by a WebContentsView at the top of the window.

const tabsEl = document.getElementById('tabs')
const keyEl = document.getElementById('key')
let state = null

window.skiffChrome.on('tabbar:state', (next) => {
  state = next
  render()
})

window.skiffChrome.on('chrome:key', (info) => {
  keyEl.textContent = `key ${info.key} handled=${info.handled} (${info.count})`
})

function render() {
  if (!state) return
  tabsEl.replaceChildren(
    ...state.tabs.map((tab) => {
      const el = document.createElement('div')
      el.className = 'tab' + (tab.active ? ' active' : '')
      const dot = document.createElement('span')
      dot.className = 'dot'
      dot.style.background = tab.colour
      const label = document.createElement('span')
      label.className = 't'
      label.textContent = tab.title
      const close = document.createElement('span')
      close.className = 'x'
      close.textContent = '×'
      close.addEventListener('mousedown', (event) => {
        event.stopPropagation()
        window.skiffChrome.send('chrome:tab-close', { instance: state.instance, id: tab.id })
      })
      el.append(dot, label, close)
      el.addEventListener('mousedown', () => {
        window.skiffChrome.send('chrome:tab-activate', { instance: state.instance, id: tab.id })
      })
      return el
    }),
  )
}

document.getElementById('new').addEventListener('mousedown', () => {
  if (state) window.skiffChrome.send('chrome:tab-new', { instance: state.instance })
})

document.getElementById('winnew').addEventListener('mousedown', () => {
  window.skiffChrome.send('chrome:window-new', {})
})
