// The rail drawn as a single window-level HTML layer (one WebContentsView per window).
// State comes from the main process (tabbar/rail snapshot); this file only renders.
//
// Geometry follows ADR-0006 in miniature: width 4, inset 0, length 120, gap 4, chips centred,
// one solid chip per tab, active at full opacity and the rest at half.

const group = document.getElementById('group')
const card = document.getElementById('card')
const swatch = document.getElementById('sw')
const cardTitle = document.getElementById('ct')

let state = null
let hoverIndex = -1

window.skiffChrome.on('rail:state', (next) => {
  state = next
  render()
})

window.addEventListener('mouseenter', () => {
  window.skiffChrome.send('chrome:rail-hover', { instance: state ? state.instance : 0, on: true })
})

window.addEventListener('mouseleave', () => {
  hoverIndex = -1
  renderCard()
  window.skiffChrome.send('chrome:rail-hover', { instance: state ? state.instance : 0, on: false })
})

function render() {
  if (!state) return
  const { width, inset, length, gap } = state.geometry
  const height = state.height || window.innerHeight
  const tabs = state.tabs
  const n = tabs.length
  const unit = n > 0 ? Math.min(length, Math.max(8, (height - 2 * gap - gap * (n - 1)) / n)) : 0
  group.style.paddingLeft = inset + 'px'
  group.replaceChildren(
    ...tabs.map((tab, i) => {
      const chip = document.createElement('div')
      chip.className = 'chip' + (tab.active ? '' : ' off')
      chip.style.width = width + 'px'
      chip.style.height = unit + 'px'
      chip.style.marginTop = i === 0 ? '0' : gap + 'px'
      chip.style.background = tab.colour
      chip.setAttribute('title', tab.title)
      chip.addEventListener('mouseenter', () => {
        hoverIndex = i
        renderCard()
      })
      chip.addEventListener('mousedown', () => {
        window.skiffChrome.send('chrome:tab-activate', { instance: state.instance, id: tab.id })
      })
      return chip
    }),
  )
  renderCard()
}

function renderCard() {
  if (!state || hoverIndex < 0 || hoverIndex >= state.tabs.length) {
    card.style.display = 'none'
    return
  }
  const tab = state.tabs[hoverIndex]
  swatch.style.background = tab.colour
  cardTitle.textContent = tab.title
  card.style.display = 'block'
  // Vertically align the card with the hovered chip.
  const chip = group.children[hoverIndex]
  if (chip) {
    const r = chip.getBoundingClientRect()
    card.style.top = Math.round(Math.max(6, r.top + r.height / 2 - 26)) + 'px'
  }
}

window.__probe_hover = (i) => {
  hoverIndex = i
  renderCard()
}
