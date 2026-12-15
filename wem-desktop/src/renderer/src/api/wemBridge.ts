/**
 * preload 白名单桥（window.wem）的取用口
 *
 * 桥的形状住在 src/shared/ipcChannels.ts，与主进程、preload 共用同一份；这里只
 * 补 Window 字段的声明，并给「不在 Electron 里」（纯浏览器调试）一个 null 出口。
 */

import type { WemBridge } from '../../../shared/ipcChannels'

export type { MenuAction, MenuKind, WindowState, WemBridge } from '../../../shared/ipcChannels'

declare global {
  interface Window {
    /** preload 注入的白名单桥；用 vite dev server 直开页面时没有 */
    wem?: WemBridge
  }
}

export function wemBridge(): WemBridge | null {
  return window.wem ?? null
}