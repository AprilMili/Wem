/**
 * Preload — 白名单桥
 *
 * contextIsolation 下 renderer 没有 Node 能力，这里只把契约里的通道交给界面
 * （docs/06-clients/desktop/02-implementation.md「IPC 通道表」）。表外一律不通：
 * 没有任意 fs、没有任意 child_process，也不把 ipcRenderer 本体交出去——文件读写
 * 与命令执行都走 daemon 的 RPC。业务通信也不经过这里，renderer 直连 daemon。
 */

import { contextBridge, ipcRenderer } from 'electron'
import type { IpcRendererEvent } from 'electron'
import { homedir } from 'node:os'
import { IPC_CHANNELS } from '../shared/ipcChannels'
import type { MenuAction, MenuKind, OpenPathOptions, WemBridge, WindowState } from '../shared/ipcChannels'
import type { DaemonStatus } from '../shared/daemonStatus'

const bridge: WemBridge = {
  daemon: {
    status: () => ipcRenderer.invoke(IPC_CHANNELS.daemonStatus),
    ensure: () => ipcRenderer.invoke(IPC_CHANNELS.daemonEnsure),
    restart: () => ipcRenderer.invoke(IPC_CHANNELS.daemonRestart),
    onStatus: (handler) => {
      const listener = (_event: IpcRendererEvent, status: DaemonStatus): void => handler(status)
      ipcRenderer.on(IPC_CHANNELS.daemonOnStatus, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.daemonOnStatus, listener)
      }
    },
  },
  window: {
    minimize: () => ipcRenderer.invoke(IPC_CHANNELS.windowMinimize),
    toggleMaximize: () => ipcRenderer.invoke(IPC_CHANNELS.windowToggleMaximize),
    close: () => ipcRenderer.invoke(IPC_CHANNELS.windowClose),
    state: () => ipcRenderer.invoke(IPC_CHANNELS.windowState),
    onState: (handler) => {
      const listener = (_event: IpcRendererEvent, state: WindowState): void => handler(state)
      ipcRenderer.on(IPC_CHANNELS.windowOnState, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.windowOnState, listener)
      }
    },
    onTrayToggle: (handler) => {
      const listener = (): void => handler()
      ipcRenderer.on(IPC_CHANNELS.windowOnTrayToggle, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.windowOnTrayToggle, listener)
      }
    },
  },
  menu: {
    popup: (kind: MenuKind, at?: { x: number; y: number }) =>
      ipcRenderer.invoke(IPC_CHANNELS.menuPopup, kind, at),
    onAction: (handler) => {
      const listener = (_event: IpcRendererEvent, action: MenuAction): void => handler(action)
      ipcRenderer.on(IPC_CHANNELS.menuOnAction, listener)
      return () => {
        ipcRenderer.removeListener(IPC_CHANNELS.menuOnAction, listener)
      }
    },
  },
  dialog: {
    openPath: (options?: OpenPathOptions) =>
      ipcRenderer.invoke(IPC_CHANNELS.dialogOpenPath, options),
  },
  app: {
    platform: process.platform === 'darwin' ? 'darwin' : process.platform === 'win32' ? 'win32' : 'linux',
    homeDir: homedir(),
    openExternal: (target: string) => ipcRenderer.invoke(IPC_CHANNELS.appOpenExternal, target),
    revealInFolder: (target: string) => ipcRenderer.invoke(IPC_CHANNELS.appRevealInFolder, target),
    ensureDir: (target: string) => ipcRenderer.invoke(IPC_CHANNELS.appEnsureDir, target),
  },
  layout: {
    read: () => ipcRenderer.invoke(IPC_CHANNELS.layoutRead),
    write: (json: string) => ipcRenderer.invoke(IPC_CHANNELS.layoutWrite, json),
  },
}

contextBridge.exposeInMainWorld('wem', bridge)
