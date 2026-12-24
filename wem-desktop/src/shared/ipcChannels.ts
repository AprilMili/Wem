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
  dialogOpenPath: 'dialog.openPath',
  appEnsureDir: 'app.ensureDir',
  layoutRead: 'layout.read',
  layoutWrite: 'layout.write',
  themeRead: 'theme.read',
  themeWrite: 'theme.write',
  themeBootstrap: 'theme.bootstrap',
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
}