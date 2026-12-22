/**
 * Monaco 的接线：本地打包（不走 CDN）、worker、主题、按扩展名选语言
 *
 * 桌面端离线是常态，`@monaco-editor/react` 默认从 CDN 拉 Monaco 那条路不能用：这里把
 * `monaco-editor` 的 ESM 直接交给 loader。worker 用 Vite 的 `?worker&inline` 内联成 Blob——
 * 生产窗口是 file:// 页面，直接 `new Worker('file:///…')` 会被 Chromium 拒，Blob 不受这个限制。
 * 主题只覆盖背景、前景、行号、选区这几个面，token 配色沿用 Monaco 自带的 vs / vs-dark 规则。
 */

import * as monaco from 'monaco-editor'
import { loader } from '@monaco-editor/react'
import type { ResolvedTheme } from '@/theme'
import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker?worker&inline'
import JsonWorker from 'monaco-editor/esm/vs/language/json/json.worker?worker&inline'
import CssWorker from 'monaco-editor/esm/vs/language/css/css.worker?worker&inline'
import HtmlWorker from 'monaco-editor/esm/vs/language/html/html.worker?worker&inline'
import TsWorker from 'monaco-editor/esm/vs/language/typescript/ts.worker?worker&inline'

self.MonacoEnvironment = {
  getWorker: (_workerId: string, label: string): Worker => {
    switch (label) {
      case 'json':
        return new JsonWorker()
      case 'css':
      case 'scss':
      case 'less':
        return new CssWorker()
      case 'html':
      case 'handlebars':
      case 'razor':
        return new HtmlWorker()
      case 'typescript':
      case 'javascript':
        return new TsWorker()
      default:
        return new EditorWorker()
    }
  },
}

loader.config({ monaco })

/** 把 CSS 颜色换成 Monaco 认的 #rrggbb：token 是 oklch，画到 1 像素画布上读回来，不自己算色彩空间 */
function cssColorToHex(css: string): string {
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = 1
  const context = canvas.getContext('2d')
  if (context === null) return '#000000'
  context.fillStyle = '#000000'
  context.fillRect(0, 0, 1, 1)
  context.fillStyle = css.trim()
  context.fillRect(0, 0, 1, 1)
  const [red, green, blue] = context.getImageData(0, 0, 1, 1).data
  return `#${[red, green, blue].map((value) => value.toString(16).padStart(2, '0')).join('')}`
}

function token(name: string): string {
  return cssColorToHex(getComputedStyle(document.documentElement).getPropertyValue(name))
}

/** 定义一个与应用令牌对齐的主题；令牌随 .dark 切换，所以每次切主题都要重新取色再定义 */
function defineMonacoTheme(theme: ResolvedTheme): void {
  monaco.editor.defineTheme(`wem-${theme}`, {
    base: theme === 'dark' ? 'vs-dark' : 'vs',
    inherit: true,
    rules: [],
    colors: {
      'editor.background': token('--background'),
      'editor.foreground': token('--foreground'),
      'editorLineNumber.foreground': token('--muted-foreground'),
      'editorLineNumber.activeForeground': token('--foreground'),
      'editor.lineHighlightBackground': `${token('--accent')}66`,
      'editor.selectionBackground': `${token('--primary')}33`,
      'editorIndentGuide.background1': token('--border'),
      'editorWidget.background': token('--popover'),
      'editorWidget.border': token('--border'),
      'editorWidget.foreground': token('--popover-foreground'),
      'scrollbarSlider.background': `${token('--foreground')}22`,
      'scrollbarSlider.hoverBackground': `${token('--foreground')}33`,
    },
  })
}

// 两套都先定义出来：Editor 挂上时 setTheme 的名字必须已经存在
defineMonacoTheme('light')
defineMonacoTheme('dark')

/** 切换应用主题后调用：按当下的令牌重新定义并启用 */
export function applyMonacoTheme(theme: ResolvedTheme): string {
  const name = `wem-${theme}`
  defineMonacoTheme(theme)
  monaco.editor.setTheme(name)
  return name
}

/** 按扩展名挑 Monaco 自带的语言；都不认就当纯文本 */
export function languageForPath(path: string): string {
  const extension = path.split('.').pop()?.toLowerCase() ?? ''
  const hit = monaco.languages
    .getLanguages()
    // registry 里的扩展名带点（".ts"），统一去掉再比
    .find((language) => language.extensions?.some((candidate) => candidate.replace(/^\./, '').toLowerCase() === extension))
  return hit?.id ?? 'plaintext'
}

export { monaco }
