/**
 * preload 白名单：通道名与桥的形状
 *
 * 主进程注册 handler、preload 暴露方法、界面取类型都从这里取，所以通道表只有
 * 一份：加一个通道要同时改这三处，漏写主进程侧就只会在运行期报「没有 handler」。
 * 表外不通——没有任意 fs、没有任意 child_process，也不把 ipcRenderer 本体交出去。
 */

import type { DaemonStatus } from './daemonStatus'

export const IPC_CHANNELS = {
  daemonStatus: 'daemon.status',
  daemonEnsure: 'daemon.ensure',
  daemonRestart: 'daemon.restart',
  daemonLogPath: 'daemon.logPath',
  daemonOnStatus: 'daemon.onStatus',
  windowToggleMaximize: 'window.toggleMaximize',
  windowOnTrayToggle: 'window.onTrayToggle',
  dialogOpenPath: 'dialog.openPath',
  appOpenExternal: 'app.openExternal',
  appRevealInFolder: 'app.revealInFolder',
} as const

/** 选文件/目录的参数：只要路径，不返回内容 */
export interface OpenPathOptions {
  kind?: 'file' | 'directory'
}

/** preload 交给界面的全部能力（contextBridge 暴露为 window.wem） */
export interface WemBridge {
  daemon: {
    status(): Promise<DaemonStatus>
    ensure(): Promise<DaemonStatus>
    restart(): Promise<DaemonStatus>
    logPath(): Promise<string>
    onStatus(handler: (status: DaemonStatus) => void): () => void
  }
  window: {
    toggleMaximize(): Promise<void>
    onTrayToggle(handler: () => void): () => void
  }
  dialog: {
    openPath(options?: OpenPathOptions): Promise<string | null>
  }
  app: {
    openExternal(target: string): Promise<void>
    revealInFolder(target: string): Promise<void>
  }
}