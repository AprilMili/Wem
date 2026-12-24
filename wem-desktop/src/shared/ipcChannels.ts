/**
 * preload 白名单：通道名与桥的形状
 *
 * 主进程注册 handler、preload 暴露方法、界面取类型都从这里取，所以通道表只有
 * 一份：加一个通道要同时改这三处，漏写主进程侧就只会在运行期报「没有 handler」。
 * 表外不通——没有任意 fs、没有任意 child_process，也不把 ipcRenderer 本体交出去。
 */

import type { DaemonStatus } from './daemonStatus'
import type { ThemeSetting } from './themeDocument'

export const IPC_CHANNELS = {
  daemonStatus: 'daemon.status',
  daemonEnsure: 'daemon.ensure',
  daemonRestart: 'daemon.restart',
  daemonOnStatus: 'daemon.onStatus',
  windowToggleMaximize: 'window.toggleMaximize',
  windowMinimize: 'window.minimize',
  windowClose: 'window.close',
  windowState: 'window.state',
  windowOnState: 'window.onState',
  windowOnTrayToggle: 'window.onTrayToggle',
  menuPopup: 'menu.popup',
  menuOnAction: 'menu.onAction',
  menuEditableTrace: 'menu.editableTrace',
  dialogOpenPath: 'dialog.openPath',
  appEnsureDir: 'app.ensureDir',
  layoutRead: 'layout.read',
  layoutWrite: 'layout.write',
  themeRead: 'theme.read',
  themeWrite: 'theme.write',
  themeBootstrap: 'theme.bootstrap',
  terminalCreate: 'terminal.create',
  terminalWrite: 'terminal.write',
  terminalResize: 'terminal.resize',
  terminalClose: 'terminal.close',
  terminalOnOutput: 'terminal.onOutput',
  terminalOnExited: 'terminal.onExited',
  terminalDebugCount: 'terminal.debugCount',
} as const

/** 选文件/目录的参数：只要路径，不返回内容 */
export interface OpenPathOptions {
  kind?: 'file' | 'directory'
}

/** 窗口外观快照：标题栏按它换「最大化 / 还原」图标，全屏时整条藏起来 */
export interface WindowState {
  maximized: boolean
  fullScreen: boolean
  /** 标题栏左侧要给系统窗口按钮让出的宽度（macOS 的红绿灯）；自己画按钮的平台为 0 */
  systemControlsInset: number
}

/** 两份弹出菜单：汉堡里的全套（app），标题栏右键的窗口菜单（window） */
export type MenuKind = 'app' | 'window'

/** 菜单里要界面来做的动作；主进程只认识这些名字 */
export type MenuAction = 'session.new' | 'folder.open' | 'settings.open'

/** 可编辑目标上的原生右键菜单一项：role 决定动作（Chromium 对当前焦点目标执行） */
export interface EditableContextMenuEntry {
  role: 'cut' | 'copy' | 'paste' | 'selectAll'
  label: string
  /** 显示用的快捷键（Electron 按平台格式化成 Ctrl+X / ⌘X） */
  accelerator: string
  enabled: boolean
}

/** 开一个终端：cwd 是工作台文件夹的绝对路径（省略落在用户家目录）；cols / rows 是初始尺寸 */
export interface TerminalCreateOptions {
  cwd?: string
  cols: number
  rows: number
}

/** 终端输出：一段原始 UTF-8 字节。跨块的半个汉字交给 xterm 自己拼 */
export interface TerminalOutputEvent {
  id: string
  data: Uint8Array
}

/** 终端进程退出（自然退出或被人关掉），exitCode 是进程退出码 */
export interface TerminalExitEvent {
  id: string
  exitCode: number
}

/** preload 交给界面的全部能力（contextBridge 暴露为 window.wem） */
export interface WemBridge {
  daemon: {
    status(): Promise<DaemonStatus>
    ensure(): Promise<DaemonStatus>
    restart(): Promise<DaemonStatus>
    onStatus(handler: (status: DaemonStatus) => void): () => void
  }
  window: {
    minimize(): Promise<void>
    toggleMaximize(): Promise<void>
    /** 与系统的关闭按钮同一条路：收进托盘，不是退出 */
    close(): Promise<void>
    state(): Promise<WindowState>
    onState(handler: (state: WindowState) => void): () => void
    onTrayToggle(handler: () => void): () => void
  }
  menu: {
    /** 弹一份菜单；at 是窗口内容区坐标（汉堡按钮正下方），不传就弹在鼠标处。菜单关掉时 resolve */
    popup(kind: MenuKind, at?: { x: number; y: number }): Promise<void>
    onAction(handler: (action: MenuAction) => void): () => void
    /** 只读的测试钩子：最近一次可编辑目标上弹出的原生菜单条目（e2e 用），没有写入能力 */
    editableTrace(): Promise<EditableContextMenuEntry[] | null>
  }
  dialog: {
    openPath(options?: OpenPathOptions): Promise<string | null>
  }
  app: {
    /** 跑在哪个平台：界面据此决定画不画汉堡菜单、要不要给红绿灯让位 */
    platform: 'darwin' | 'win32' | 'linux'
    /** 用户家目录（preload 直接给的常量，不走 IPC）：个人空间的默认路径挂在它下面 */
    homeDir: string
    /** 确保一个目录存在（没有就建，连带父目录）。个人空间的路径第一次用之前还没有它 */
    ensureDir(target: string): Promise<void>
  }
  /** 界面布局的本地配置（主进程存一份，窗口尺寸同住一份文件） */
  layout: {
    read(): Promise<string | null>
    write(json: string): Promise<void>
  }
  /** 主题与模式（存在 desktop-config.json，与布局同一份文件） */
  theme: {
    read(): Promise<ThemeSetting>
    write(setting: ThemeSetting): Promise<void>
    /** 首屏同步引导：页面 <head> 在首次绘制前调用，拿到当前主题与模式 */
    bootstrap(): ThemeSetting
  }
  /**
   * 本地终端（node-pty 跑在 Electron 主进程，xterm.js 在渲染端）：与 daemon 无关，
   * 不经过 RPC，也不和 agent 的后台命令工具共享任何状态。
   */
  terminal: {
    /** 起一个伪终端，返回它的 id（终端归调用它的窗口所有） */
    create(options: TerminalCreateOptions): Promise<string>
    /** 写输入：普通键入传字符串，二进制（onBinary）传字节 */
    write(id: string, data: string | Uint8Array): Promise<void>
    resize(id: string, cols: number, rows: number): Promise<void>
    /** kill 并等进程退出；已经退出或不存在是 no-op */
    close(id: string): Promise<void>
    /** 输出推送，返回退订函数 */
    onOutput(handler: (event: TerminalOutputEvent) => void): () => void
    /** 进程退出推送，返回退订函数 */
    onExited(handler: (event: TerminalExitEvent) => void): () => void
    /** 只读的存活终端数：e2e 验证关标签 / 重载后没有残留终端 */
    debugCount(): Promise<number>
  }
}