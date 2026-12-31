// Preload for the chrome WebContentsViews (tab bar, rail).
// A narrow bridge: chrome pages talk to the main process through named channels only.

const { contextBridge, ipcRenderer } = require('electron')

contextBridge.exposeInMainWorld('skiffChrome', {
  send: (channel, payload) => {
    if (channel.startsWith('chrome:')) ipcRenderer.send(channel, payload || {})
  },
  on: (channel, callback) => {
    if (channel.startsWith('tabbar:') || channel.startsWith('rail:') || channel.startsWith('chrome:')) {
      ipcRenderer.on(channel, (_event, payload) => callback(payload))
    }
  },
})
