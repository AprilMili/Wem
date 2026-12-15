/**
 * 菜单的 Electron 接线：装应用菜单、弹菜单、接快捷键。条目本身在 menuTemplate.ts
 */

import { BrowserWindow, Menu } from 'electron'
import type { Input, Point } from 'electron'
import { IPC_CHANNELS } from '../shared/ipcChannels'
import type { MenuKind } from '../shared/ipcChannels'
import { appMenuTemplate, darwinApplicationMenuTemplate, pcMenuShortcut, windowMenuTemplate } from './menuTemplate'
import type { MenuHandlers } from './menuTemplate'
import { toggleMaximize } from './windowState'

export interface MenuHooks {
  /** 帮助 → 打开日志目录（托盘菜单里那一项走的是同一个目录） */
  openLogDir(): void
}

export interface Menus {
  /** macOS 设应用菜单；其他平台清掉默认的 File/Edit/View */
  install(): void
  /** 弹一份菜单：汉堡传按钮正下方的点，右键不传（弹在鼠标处）；菜单关掉时 resolve */
  popup(window: BrowserWindow, kind: MenuKind, at?: Point): Promise<void>
  /** 没有应用菜单的平台，主进程能力的那几组快捷键在这里接（挂在 webContents 的 before-input-event 上） */
  interceptShortcut(event: { preventDefault(): void }, input: Input, window: BrowserWindow): void
}

const isMac = process.platform === 'darwin'

export function createMenus(hooks: MenuHooks): Menus {
  /** 动作落到哪个窗口：弹出菜单就是它自己，应用菜单是当前聚焦的那个 */
  const handlersFor = (target: () => BrowserWindow | null): MenuHandlers => ({
    sendAction: (action) => target()?.webContents.send(IPC_CHANNELS.menuOnAction, action),
    minimize: () => target()?.minimize(),
    toggleMaximize: () => {
      const window = target()
      if (window !== null) toggleMaximize(window)
    },
    close: () => target()?.close(),
    reload: () => target()?.webContents.reload(),
    toggleDevTools: () => target()?.webContents.toggleDevTools(),
    toggleFullScreen: () => {
      const window = target()
      if (window !== null) window.setFullScreen(!window.isFullScreen())
    },
    openLogDir: hooks.openLogDir,
  })

  return {
    install() {
      Menu.setApplicationMenu(
        isMac ? Menu.buildFromTemplate(darwinApplicationMenuTemplate(handlersFor(() => BrowserWindow.getFocusedWindow()))) : null,
      )
    },
    popup(window, kind, at) {
      const handlers = handlersFor(() => window)
      const template =
        kind === 'window' ? windowMenuTemplate(handlers, window.isMaximized()) : appMenuTemplate(handlers, window.isMaximized())
      return new Promise((resolve) => {
        Menu.buildFromTemplate(template).popup({
          window,
          ...(at === undefined ? {} : { x: Math.round(at.x), y: Math.round(at.y) }),
          callback: () => resolve(),
        })
      })
    },
    interceptShortcut(event, input, window) {
      if (isMac || input.type !== 'keyDown' || input.isAutoRepeat) return
      const shortcut = pcMenuShortcut(input)
      if (shortcut === null) return
      event.preventDefault()
      switch (shortcut) {
        case 'reload':
          window.webContents.reload()
          break
        case 'forceReload':
          window.webContents.reloadIgnoringCache()
          break
        case 'toggleDevTools':
          window.webContents.toggleDevTools()
          break
        case 'toggleFullScreen':
          window.setFullScreen(!window.isFullScreen())
          break
      }
    },
  }
}