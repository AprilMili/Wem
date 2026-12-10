/**
 * Preload — 白名单桥
 *
 * contextIsolation 下 renderer 没有 Node 能力，这里只把契约里的十个通道交给界面
 * （docs/06-clients/desktop/02-implementation.md「IPC 通道表」）。表外一律不通：
 * 没有任意 fs、没有任意 child_process，也不把 ipcRenderer 本体交出去——文件读写
 * 与命令执行都走 daemon 的 RPC。业务通信也不经过这里，renderer 直连 daemon。
 */

import { contextBridge, ipcRenderer } from 'electron'
import type { IpcRendererEvent } from 'electron'
import { IPC_CHANNELS } from '../shared/ipcChannels'
import type { OpenPathOptions, WemBridge } from '../shared/ipcChannels'
import type { DaemonStatus } from '../shared/daemonStatus'

const bridge: WemBridge = {
  daemon: {
    status: () => ipcRenderer.invoke(IPC_CHANNELS.daemonStatus),
    ensure: () => ipcRenderer.invoke(IPC_CHANNELS.daemonEnsure),
    restart: () => ipcRenderer.invoke(IPC_CHANNELS.daemonRestart),
    logPath: () => ipcRenderer.invoke(IPC_CHANNELS.daemonLogPath),
    onStatus: (handler) => {
      const listener = (_event: IpcRendererEvent, status: DaemonStatus): void => handler(status)
      ipcRenderer.on(IPC_CHANNELS.daemonOnStatus, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.daemonOnStatus, listener)
      }
    },
  },
  window: {
    toggleMaximize: () => ipcRenderer.invoke(IPC_CHANNELS.windowToggleMaximize),
    onTrayToggle: (handler) => {
      const listener = (): void => handler()
      ipcRenderer.on(IPC_CHANNELS.windowOnTrayToggle, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.windowOnTrayToggle, listener)
      }
    },
  },
  dialog: {
    openPath: (options?: OpenPathOptions) =>
      ipcRenderer.invoke(IPC_CHANNELS.dialogOpenPath, options),
  },
  app: {
    openExternal: (target: string) => ipcRenderer.invoke(IPC_CHANNELS.appOpenExternal, target),
    revealInFolder: (target: string) => ipcRenderer.invoke(IPC_CHANNELS.appRevealInFolder, target),
  },
  layout: {
    read: () => ipcRenderer.invoke(IPC_CHANNELS.layoutRead),
    write: (json: string) => ipcRenderer.invoke(IPC_CHANNELS.layoutWrite, json),
  },
}

contextBridge.exposeInMainWorld('wem', bridge)
