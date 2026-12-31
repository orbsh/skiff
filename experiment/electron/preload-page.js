// Preload for page WebContentsViews: the same page-facing names CEF's V8 handler injects
// (__skiff_invoke / __skiff_on_answer / __skiff_id), backed by ipcRenderer instead of a V8 handler.
//
// CEF shape: invoke(id, json) is fire-and-forget; the answer arrives later through the registered
// on_answer callback. The main process answers with `skiff:answer`.

const { contextBridge, ipcRenderer } = require('electron')

let nextId = 0
let onAnswer = null

contextBridge.exposeInMainWorld('__skiff_invoke', (id, request) => {
  ipcRenderer.send('skiff:invoke', { id, request })
})

contextBridge.exposeInMainWorld('__skiff_on_answer', (callback) => {
  onAnswer = callback
})

contextBridge.exposeInMainWorld('__skiff_id', () => ++nextId)

ipcRenderer.on('skiff:answer', (_event, { id, answer }) => {
  if (typeof onAnswer === 'function') onAnswer(id, answer)
})
