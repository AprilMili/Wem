/**
 * 菜单模板：macOS 应用菜单、标题栏上的汉堡、标题栏右键的窗口菜单，三处共用同一组条目
 *
 * 这里只造数据，不碰 Electron 的运行时（类型都是 type import），node --test 里直接验得了：
 * 哪一项接哪个动作、快捷键写的是哪组键、最大化时窗口菜单怎么改口。
 *
 * Windows / Linux 不设应用菜单——File/Edit/View 的入口由汉堡接管——靠菜单角色兜底的快捷键
 * 就得自己接：主进程做得了的（重载、开发者工具、全屏）在 before-input-event 里做
 * （pcMenuShortcut），界面才能做的（新建对话、打开文件夹、设置）推给界面。复制粘贴不在
 * 此列：Blink 在 Windows 上自己处理，没有菜单照样触发 copy/paste 事件。
 * macOS 的菜单栏是系统的一部分（Cmd+Q、Cmd+H、Cmd+W 都挂在上面），照常设一份。
 */

import type { Input, MenuItemConstructorOptions } from 'electron'
import type { MenuAction } from '../shared/ipcChannels'

/** 菜单项落到动作上的几个出口；主进程与测试都从这里接 */
export interface MenuHandlers {
  /** 交给界面执行的动作 */
  sendAction(action: MenuAction): void
  minimize(): void
  toggleMaximize(): void
  close(): void
  reload(): void
  toggleDevTools(): void
  toggleFullScreen(): void
  openLogDir(): void
}

const isMac = process.platform === 'darwin'

function fileItems(handlers: MenuHandlers): MenuItemConstructorOptions[] {
  return [
    { label: '新建对话', accelerator: 'CmdOrCtrl+N', click: () => handlers.sendAction('session.new') },
    { label: '打开文件夹…', click: () => handlers.sendAction('folder.open') },
    { label: '设置', accelerator: 'CmdOrCtrl+,', click: () => handlers.sendAction('settings.open') },
  ]
}

/** 窗口菜单：最小化 / 最大化或还原 / 关闭。标题栏右键弹的是它，汉堡与 macOS 应用菜单的「窗口」也是 */
export function windowMenuTemplate(handlers: MenuHandlers, maximized: boolean): MenuItemConstructorOptions[] {
  if (isMac) {
    // macOS 走角色：Cmd+M、Cmd+W 这些键等效与系统习惯一致
    return [{ role: 'minimize' }, { role: 'zoom' }, { type: 'separator' }, { role: 'close' }]
  }
  return [
    { label: '最小化', click: handlers.minimize },
    { label: maximized ? '还原' : '最大化', click: handlers.toggleMaximize },
    { type: 'separator' },
    { label: '关闭', click: handlers.close },
  ]
}

function viewMenuTemplate(handlers: MenuHandlers): MenuItemConstructorOptions {
  return {
    label: '查看',
    submenu: [
      { label: '重新加载', accelerator: 'CmdOrCtrl+R', click: handlers.reload },
      { label: '切换开发者工具', accelerator: 'CmdOrCtrl+Shift+I', click: handlers.toggleDevTools },
      { label: '切换全屏', accelerator: isMac ? 'Ctrl+Command+F' : 'F11', click: handlers.toggleFullScreen },
    ],
  }
}

function helpMenuTemplate(handlers: MenuHandlers): MenuItemConstructorOptions {
  return {
    label: '帮助',
    submenu: [
      { label: '打开日志目录', click: handlers.openLogDir },
      { role: 'about', label: '关于 Wem' },
    ],
  }
}

/** 汉堡菜单：新建对话、打开文件夹、设置，查看 / 窗口 / 帮助收成子菜单 */
export function appMenuTemplate(handlers: MenuHandlers, maximized: boolean): MenuItemConstructorOptions[] {
  return [
    ...fileItems(handlers),
    { type: 'separator' },
    viewMenuTemplate(handlers),
    { label: '窗口', submenu: windowMenuTemplate(handlers, maximized) },
    helpMenuTemplate(handlers),
  ]
}

/** macOS 应用菜单：第一项交给系统的 appMenu（关于、服务、隐藏、退出），其余与汉堡同源 */
export function darwinApplicationMenuTemplate(handlers: MenuHandlers): MenuItemConstructorOptions[] {
  return [
    { role: 'appMenu' },
    { label: '文件', submenu: fileItems(handlers) },
    {
      label: '编辑',
      submenu: [
        { role: 'undo', label: '撤销' },
        { role: 'redo', label: '重做' },
        { type: 'separator' },
        { role: 'cut', label: '剪切' },
        { role: 'copy', label: '复制' },
        { role: 'paste', label: '粘贴' },
        { role: 'selectAll', label: '全选' },
      ],
    },
    viewMenuTemplate(handlers),
    { label: '窗口', submenu: windowMenuTemplate(handlers, false) },
    helpMenuTemplate(handlers),
  ]
}

/** 没有应用菜单的平台，由主进程自己接的那几组键 */
export type PcMenuShortcut = 'reload' | 'forceReload' | 'toggleDevTools' | 'toggleFullScreen'

export type ShortcutInput = Pick<Input, 'type' | 'code' | 'control' | 'alt' | 'shift' | 'meta'>

/**
 * 按键 → 主进程接的快捷键；不是这几组返回 null。
 * 认 code 不认 key：输入法、大小写锁定都改不了 code。
 */
export function pcMenuShortcut(input: ShortcutInput): PcMenuShortcut | null {
  if (input.alt || input.meta) return null
  if (!input.control) {
    if (input.code === 'F12') return 'toggleDevTools'
    return input.code === 'F11' ? 'toggleFullScreen' : null
  }
  if (input.code === 'KeyI') return input.shift ? 'toggleDevTools' : null
  if (input.code === 'KeyR') return input.shift ? 'forceReload' : 'reload'
  return null
}