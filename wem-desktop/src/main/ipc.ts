/**
 * 主进程侧的 IPC：白名单注册 + 参数校验
 *
 * 只注册 shared/ipcChannels.ts 里的通道。通道表之外没有 handler——界面
 * invoke 一个不存在的通道会被 Electron 直接拒绝，不需要额外拦截。
 *
 * 参数一律当不可信输入处理：路径只收绝对路径（ensureDir 要在磁盘上建目录，相对路径的语义取决于
 * 主进程的工作目录，不能收），选项只收枚举值。
 */

import { BrowserWindow, dialog, ipcMain } from 'electron'
import type { IpcMainInvokeEvent } from 'electron'
import { mkdir } from 'node:fs/promises'
import path from 'node:path'
import { IPC_CHANNELS } from '../shared/ipcChannels'
import type { MenuKind } from '../shared/ipcChannels'
import { readConfig, writeConfig } from './config'
import { normalizeThemeSetting, readThemeSetting } from '../shared/themeDocument'
import type { Menus } from './menu'
import type { DaemonSupervisor } from './supervisor'
import type { TerminalManager, TerminalRequest } from './terminal'
import { toggleMaximize, windowStateOf } from './windowState'

/** 布局是一段 JSON；上限只防界面把配置文件撑爆，正常布局不到 2KB */
const MAX_LAYOUT_BYTES = 64 * 1024
/** 终端初始尺寸上限：再大也没有屏幕画得下，只防离谱数字把 ConPTY 撑坏 */
const TERMINAL_COLS_MAX = 1000
const TERMINAL_ROWS_MAX = 500
/** 一次写入的上限（字节）：防一次 IPC 把主进程内存撑爆；正常键入与粘贴远小于它 */
const MAX_TERMINAL_WRITE_BYTES = 1024 * 1024

export function registerIpc(supervisor: DaemonSupervisor, menus: Menus, terminals: TerminalManager): void {
  // ─── daemon ────────────────────────────────────────────────
  ipcMain.handle(IPC_CHANNELS.daemonStatus, () => supervisor.status())
  ipcMain.handle(IPC_CHANNELS.daemonEnsure, () => supervisor.ensureStarted())
  ipcMain.handle(IPC_CHANNELS.daemonRestart, () => supervisor.restart())

  // ─── 窗口（标题栏上的三个按钮与状态；关窗走 close 事件，仍是收进托盘）──────
  ipcMain.handle(IPC_CHANNELS.windowToggleMaximize, (event) => toggleMaximize(windowOf(event)))
  ipcMain.handle(IPC_CHANNELS.windowMinimize, (event) => windowOf(event).minimize())
  ipcMain.handle(IPC_CHANNELS.windowClose, (event) => windowOf(event).close())
  ipcMain.handle(IPC_CHANNELS.windowState, (event) => windowStateOf(windowOf(event)))

  // ─── 菜单（汉堡 / 标题栏右键）：条目里界面才能做的，主进程经 menu.onAction 推回去 ───
  ipcMain.handle(IPC_CHANNELS.menuPopup, (event, kind: unknown, at: unknown) =>
    menus.popup(windowOf(event), readMenuKind(kind), readPoint(at)),
  )
  // 只读的测试钩子：最近一次输入框/可编辑区右键弹出的原生菜单条目，没有写入能力
  ipcMain.handle(IPC_CHANNELS.menuEditableTrace, () => menus.lastEditableMenu())

  // ─── 对话框与系统默认应用（只传路径，不传文件内容）────────────
  ipcMain.handle(IPC_CHANNELS.dialogOpenPath, async (_event, options: unknown) => {
    const kind = readOpenPathKind(options)
    const result = await dialog.showOpenDialog({
      properties: [kind === 'directory' ? 'openDirectory' : 'openFile'],
    })
    return result.filePaths[0] ?? null
  })
  ipcMain.handle(IPC_CHANNELS.appEnsureDir, async (_event, target: unknown) => {
    // 路径上已经有个同名文件时 mkdir 会抛，原样交回界面——那确实是打不开
    await mkdir(absolutePath(target, IPC_CHANNELS.appEnsureDir), { recursive: true })
  })

  // ─── 布局（界面的本地配置，与窗口尺寸同一份文件）────────────────
  ipcMain.handle(IPC_CHANNELS.layoutRead, () => {
    const { layout } = readConfig()
    return layout === undefined ? null : JSON.stringify(layout)
  })
  ipcMain.handle(IPC_CHANNELS.layoutWrite, (_event, raw: unknown) => {
    if (typeof raw !== 'string' || raw.length > MAX_LAYOUT_BYTES) {
      throw new Error(`${IPC_CHANNELS.layoutWrite} 只接受不超过 ${MAX_LAYOUT_BYTES} 字节的 JSON 字符串`)
    }
    // 解析失败直接抛回界面：布局坏了要让人知道，不能静默丢掉用户排好的位置
    const layout: unknown = JSON.parse(raw)
    writeConfig({ ...readConfig(), layout })
  })

  // ─── 主题（与布局同一份本地配置；只收 { id, mode }，照白名单校验）────
  ipcMain.handle(IPC_CHANNELS.themeRead, () => normalizeThemeSetting(readConfig().theme))
  ipcMain.handle(IPC_CHANNELS.themeWrite, (_event, value: unknown) => {
    const setting = readThemeSetting(value)
    if (setting === null) {
      throw new Error(`${IPC_CHANNELS.themeWrite} 只接受 { id: 'wem', mode: 'system' | 'light' | 'dark' }`)
    }
    writeConfig({ ...readConfig(), theme: setting })
  })
  // 首屏同步读：页面 <head> 的脚本在首次绘制前拿当前主题与模式（sendSync，不走 handle）
  ipcMain.on(IPC_CHANNELS.themeBootstrap, (event) => {
    event.returnValue = normalizeThemeSetting(readConfig().theme)
  })

  // ─── 终端（本地 pty，归窗口所有；只收形状合法的参数，操作别的窗口的终端会被拒）────
  ipcMain.handle(IPC_CHANNELS.terminalCreate, (event, options: unknown) =>
    terminals.create(event.sender, readTerminalOptions(options)),
  )
  ipcMain.handle(IPC_CHANNELS.terminalWrite, (event, id: unknown, data: unknown) => {
    terminals.write(event.sender.id, readTerminalId(id), readTerminalInput(data))
  })
  ipcMain.handle(IPC_CHANNELS.terminalResize, (event, id: unknown, cols: unknown, rows: unknown) => {
    terminals.resize(
      event.sender.id,
      readTerminalId(id),
      readTerminalDimension(cols, 'cols', TERMINAL_COLS_MAX),
      readTerminalDimension(rows, 'rows', TERMINAL_ROWS_MAX),
    )
  })
  ipcMain.handle(IPC_CHANNELS.terminalClose, (event, id: unknown) =>
    terminals.close(event.sender.id, readTerminalId(id)),
  )
  // 只读的测试钩子：e2e 验关标签 / 重载后主进程没有残留终端，没有写入能力
  ipcMain.handle(IPC_CHANNELS.terminalDebugCount, () => terminals.count())
}

/** 发请求的 webContents 属于哪个窗口。preload 只装在主窗口里，拿不到就是接线错了，直接抛 */
function windowOf(event: IpcMainInvokeEvent): BrowserWindow {
  const window = BrowserWindow.fromWebContents(event.sender)
  if (window === null) throw new Error('请求来自不属于任何窗口的 webContents')
  return window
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

function readMenuKind(value: unknown): MenuKind {
  if (value === 'app' || value === 'window') return value
  throw new Error(`${IPC_CHANNELS.menuPopup} 只接受 app 或 window`)
}

/** 汉堡按钮正下方的点（窗口内容区坐标）；右键不传，菜单弹在鼠标处 */
function readPoint(value: unknown): { x: number; y: number } | undefined {
  if (value === undefined || value === null) return undefined
  const { x, y } = (typeof value === 'object' ? value : {}) as { x?: unknown; y?: unknown }
  if (typeof x !== 'number' || typeof y !== 'number' || !Number.isFinite(x) || !Number.isFinite(y)) {
    throw new Error(`${IPC_CHANNELS.menuPopup} 的位置只接受两个有限数字 { x, y }`)
  }
  return { x, y }
}

function readTerminalOptions(value: unknown): TerminalRequest {
  if (typeof value !== 'object' || value === null) {
    throw new Error(`${IPC_CHANNELS.terminalCreate} 只接受 { cwd?, cols, rows }`)
  }
  const { cwd, cols, rows } = value as { cwd?: unknown; cols?: unknown; rows?: unknown }
  if (cwd !== undefined && (typeof cwd !== 'string' || !path.isAbsolute(cwd))) {
    throw new Error(`${IPC_CHANNELS.terminalCreate} 的 cwd 只接受绝对路径`)
  }
  return {
    cwd: cwd as string | undefined,
    cols: readTerminalDimension(cols, 'cols', TERMINAL_COLS_MAX),
    rows: readTerminalDimension(rows, 'rows', TERMINAL_ROWS_MAX),
  }
}

function readTerminalDimension(value: unknown, name: string, max: number): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > max) {
    throw new Error(`${IPC_CHANNELS.terminalCreate} 的 ${name} 只接受 1 到 ${max} 的整数`)
  }
  return value
}

function readTerminalId(value: unknown): string {
  if (typeof value !== 'string' || value.length === 0 || value.length > 64) {
    throw new Error('终端 id 只接受非空短字符串')
  }
  return value
}

function readTerminalInput(value: unknown): string | Uint8Array {
  if (typeof value === 'string') {
    if (Buffer.byteLength(value, 'utf8') > MAX_TERMINAL_WRITE_BYTES) {
      throw new Error(`终端一次写入不能超过 ${MAX_TERMINAL_WRITE_BYTES} 字节`)
    }
    return value
  }
  if (value instanceof Uint8Array) {
    if (value.byteLength > MAX_TERMINAL_WRITE_BYTES) {
      throw new Error(`终端一次写入不能超过 ${MAX_TERMINAL_WRITE_BYTES} 字节`)
    }
    return value
  }
  throw new Error('终端写入只接受字符串或字节')
}
