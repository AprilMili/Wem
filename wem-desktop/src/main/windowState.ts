/**
 * 窗口外观：给界面的快照、最大化切换、macOS 红绿灯的几何
 *
 * 红绿灯是系统画的，位置由我们定；界面要在标题栏左侧让出同样宽的一段。两个数出自
 * 同一个几何，所以住在一起，免得各算各的对不齐。
 */

import type { BrowserWindow } from 'electron'
import type { WindowState } from '../shared/ipcChannels'

/** 标题栏高度（CSS px，与界面 TitleBar 的 h-9 是同一个值）：红绿灯在它里面垂直居中 */
export const TITLE_BAR_HEIGHT = 36
/** macOS 红绿灯是 12px 的圆钮，钮与钮之间 8px */
const TRAFFIC_LIGHT_SIZE = 12
const TRAFFIC_LIGHT_GAP = 8

export const TRAFFIC_LIGHT_POSITION = {
  x: 12,
  y: Math.round((TITLE_BAR_HEIGHT - TRAFFIC_LIGHT_SIZE) / 2),
}

/** 三个钮、两组间距，右侧再留一个钮的宽度与后面的内容隔开 */
export const TRAFFIC_LIGHT_INSET =
  TRAFFIC_LIGHT_POSITION.x + TRAFFIC_LIGHT_SIZE * 4 + TRAFFIC_LIGHT_GAP * 2

export function windowStateOf(window: BrowserWindow): WindowState {
  return {
    maximized: window.isMaximized(),
    fullScreen: window.isFullScreen(),
    systemControlsInset: process.platform === 'darwin' ? TRAFFIC_LIGHT_INSET : 0,
  }
}

export function toggleMaximize(window: BrowserWindow): void {
  if (window.isMaximized()) window.unmaximize()
  else window.maximize()
}