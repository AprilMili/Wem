/**
 * xterm 主题：背景 / 前景 / 光标 / 选区从 CSS 变量现读，ANSI 16 色用 ansiPalette 的亮暗两套
 *
 * 令牌值是 oklch()，选区还带 alpha；xterm 的任意 CSS 颜色只认不透明，所以先落到
 * #rrggbb[aa] 再交过去。data-mode 或文件主题（写 data-theme + html 内联变量）一变就重读。
 */

import type { ITheme } from '@xterm/xterm'
import type { Mode } from '../../../../shared/themeDocument'
import { ANSI_PALETTE } from './ansiPalette'

let canvas: HTMLCanvasElement | null = null
let context: CanvasRenderingContext2D | null = null

function toHexCss(value: string): string {
  if (canvas === null) {
    canvas = document.createElement('canvas')
    canvas.width = 1
    canvas.height = 1
    context = canvas.getContext('2d', { willReadFrequently: true })
  }
  if (context === null) return value
  context.clearRect(0, 0, 1, 1)
  context.fillStyle = value
  context.fillRect(0, 0, 1, 1)
  const [r, g, b, a] = context.getImageData(0, 0, 1, 1).data
  const hex = (channel: number): string => channel.toString(16).padStart(2, '0')
  return a === 255 ? `#${hex(r)}${hex(g)}${hex(b)}` : `#${hex(r)}${hex(g)}${hex(b)}${hex(a)}`
}

/** 当下 <html> 上某个令牌的值（含文件主题的内联覆盖）；取不到就不给，让 xterm 用默认值 */
function tokenColor(name: string): string | undefined {
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim()
  return value === '' ? undefined : toHexCss(value)
}

export function terminalMode(): Mode {
  return document.documentElement.dataset['mode'] === 'dark' ? 'dark' : 'light'
}

export function readTerminalTheme(): ITheme {
  const background = tokenColor('--code-bg')
  const foreground = tokenColor('--foreground')
  const selection = tokenColor('--selection')
  return {
    ...(background === undefined ? {} : { background, cursorAccent: background }),
    ...(foreground === undefined ? {} : { foreground, cursor: foreground }),
    ...(selection === undefined ? {} : { selectionBackground: selection }),
    ...ANSI_PALETTE[terminalMode()],
  }
}

/** 观察主题变化：applyTheme 改 data-mode / data-theme，文件主题还会写 html 的内联变量（style 属性） */
export function observeTerminalTheme(handler: (theme: ITheme) => void): () => void {
  const observer = new MutationObserver(() => {
    handler(readTerminalTheme())
  })
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['data-mode', 'data-theme', 'style'],
  })
  return () => observer.disconnect()
}

/** 终端等宽字体栈：与代码、编辑器同一支（tokens.css 的 --font-mono） */
export function readMonoFontFamily(): string {
  const value = getComputedStyle(document.documentElement).getPropertyValue('--font-mono').trim()
  return value === '' ? 'monospace' : value
}