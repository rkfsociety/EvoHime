import { contextBridge, ipcRenderer } from 'electron'

import type { EvoHimeUpdaterApi, UpdaterUiStatus, UpdaterWindowSize } from '@shared/updater'

const api: EvoHimeUpdaterApi = {
  getStatus: () => ipcRenderer.invoke('updater.get-status') as Promise<UpdaterUiStatus>,
  subscribe(listener) {
    const handler = (_event: Electron.IpcRendererEvent, status: UpdaterUiStatus): void => listener(status)
    ipcRenderer.on('updater.status', handler)
    return () => ipcRenderer.removeListener('updater.status', handler)
  },
  close: () => ipcRenderer.invoke('updater.close') as Promise<void>,
  minimize: () => ipcRenderer.invoke('updater.minimize') as Promise<void>,
  hideToTray: () => ipcRenderer.invoke('updater.hide-to-tray') as Promise<void>,
  retry: () => ipcRenderer.invoke('updater.retry') as Promise<void>,
  copyError: () => ipcRenderer.invoke('updater.copy-error') as Promise<void>,
  skip: () => ipcRenderer.invoke('updater.skip') as Promise<void>,
  resize: (size: UpdaterWindowSize) => ipcRenderer.invoke('updater.resize', size) as Promise<void>
}

contextBridge.exposeInMainWorld('evohimeUpdater', Object.freeze(api))
