/**
 * 主进程侧的 IPC：白名单注册 + 参数校验
 *
 * 只注册 shared/ipcChannels.ts 里的十个通道。通道表之外没有 handler——界面
 * invoke 一个不存在的通道会被 Electron 直接拒绝，不需要额外拦截。
 *
 * 参数一律当不可信输入处理：路径只收绝对路径（openExternal / revealInFolder 要
 * 交给系统去打开，相对路径的语义取决于主进程的工作目录，不能收），选项只收枚举值。
 */

import { BrowserWindow, dialog, ipcMain, shell } from 'electron'
import path from 'node:path'
import { IPC_CHANNELS } from '../../shared/ipcChannels'
import type { DaemonSupervisor } from '../supervisor'

export function registerIpc(supervisor: DaemonSupervisor): void {
  // ─── daemon ────────────────────────────────────────────────
  ipcMain.handle(IPC_CHANNELS.daemonStatus, () => supervisor.status())
  ipcMain.handle(IPC_CHANNELS.daemonEnsure, () => supervisor.ensureStarted())
  ipcMain.handle(IPC_CHANNELS.daemonRestart, () => supervisor.restart())
  ipcMain.handle(IPC_CHANNELS.daemonLogPath, () => supervisor.logPath())

  // ─── 窗口 ──────────────────────────────────────────────────
  ipcMain.handle(IPC_CHANNELS.windowToggleMaximize, (event) => {
    const window = BrowserWindow.fromWebContents(event.sender)
    if (window === null) return
    if (window.isMaximized()) window.unmaximize()
    else window.maximize()
  })

  // ─── 对话框与系统默认应用（只传路径，不传文件内容）────────────
  ipcMain.handle(IPC_CHANNELS.dialogOpenPath, async (_event, options: unknown) => {
    const kind = readOpenPathKind(options)
    const result = await dialog.showOpenDialog({
      properties: [kind === 'directory' ? 'openDirectory' : 'openFile'],
    })
    return result.filePaths[0] ?? null
  })
  ipcMain.handle(IPC_CHANNELS.appOpenExternal, async (_event, target: unknown) => {
    await shell.openPath(absolutePath(target, IPC_CHANNELS.appOpenExternal))
  })
  ipcMain.handle(IPC_CHANNELS.appRevealInFolder, (_event, target: unknown) => {
    shell.showItemInFolder(absolutePath(target, IPC_CHANNELS.appRevealInFolder))
  })
}

function absolutePath(value: unknown, channel: string): string {
  if (typeof value !== 'string' || !path.isAbsolute(value)) {
    throw new Error(`${channel} 只接受绝对路径`)
  }
  return value
}

function readOpenPathKind(value: unknown): 'file' | 'directory' {
  if (value === undefined || value === null) return 'file'
  if (typeof value !== 'object' || !('kind' in value) || value.kind === undefined) return 'file'
  if (value.kind === 'file' || value.kind === 'directory') return value.kind
  throw new Error(`${IPC_CHANNELS.dialogOpenPath} 的 kind 只能是 file 或 directory`)
}