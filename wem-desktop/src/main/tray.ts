/**
 * 托盘：一个图标 + 四项菜单
 *
 * 菜单只有四项：显示窗口 / 打开日志目录 / 重启 daemon / 退出。「重启 daemon」只在
 * daemon 是自己拉起的时候可用——别人的 daemon 我们动不了，置灰并把原因写进菜单项，
 * 别让用户点了没反应还以为坏了。
 */

import { Menu, Tray, nativeImage } from 'electron'
import type { MenuItemConstructorOptions } from 'electron'

export interface TrayHandlers {
  /** daemon 的生命周期归不归我们（决定「重启 daemon」能不能点） */
  isDaemonOwned(): boolean
  showWindow(): void
  openLogDir(): void
  restartDaemon(): void
  quit(): void
}

export interface AppTray {
  /** 按当前归属重建菜单；owned 会变（自己拉起→崩溃判失败、复用别人的） */
  refresh(): void
  destroy(): void
}

export function createTray(iconPath: string, handlers: TrayHandlers): AppTray {
  const icon = nativeImage.createFromPath(iconPath)
  if (icon.isEmpty()) {
    // 空图会变成托盘区里一个看不见的图标：留痕，别让人以为托盘没做
    console.warn(`[tray] 读取托盘图标失败（空图）：${iconPath}`)
  }
  const tray = new Tray(icon)
  tray.setToolTip('Wem')

  const refresh = (): void => {
    const owned = handlers.isDaemonOwned()
    const template: MenuItemConstructorOptions[] = [
      { label: '显示窗口', click: handlers.showWindow },
      { label: '打开日志目录', click: handlers.openLogDir },
      {
        label: owned ? '重启 daemon' : '重启 daemon（这是别处启动的 daemon）',
        enabled: owned,
        click: handlers.restartDaemon,
      },
      { type: 'separator' },
      { label: '退出', click: handlers.quit },
    ]
    tray.setContextMenu(Menu.buildFromTemplate(template))
  }
  refresh()
  // 左键点图标：唤出窗口（Windows / Linux 的常见期待；macOS 走菜单）
  tray.on('click', handlers.showWindow)

  return {
    refresh,
    destroy: () => tray.destroy(),
  }
}