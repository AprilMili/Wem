/**
 * Monaco 的接线：本地打包（不走 CDN）、worker、主题、按扩展名选语言
 *
 * 桌面端离线是常态，`@monaco-editor/react` 默认从 CDN 拉 Monaco 那条路不能用：这里把
 * `monaco-editor` 的 ESM 直接交给 loader。worker 用 Vite 的 `?worker&inline` 内联成 Blob——
 * 生产窗口是 file:// 页面，直接 `new Worker('file:///…')` 会被 Chromium 拒，Blob 不受这个限制。
 * 主题每次重读当下的 CSS 令牌：主题名带主题 id 与模式（wem-<id>-<mode>），base 按模式取
 * vs / vs-dark，语法规则用九类 syntax-*；半透明令牌（选区、滚动条）先叠在 code-bg 上再交给 Monaco。
 */

import * as monaco from 'monaco-editor'
import { loader } from '@monaco-editor/react'
import type { Mode } from '../../../../shared/themeDocument'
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

/** 主题名：带上主题 id 与模式，两套文件主题切来切去不会撞名 */
export function monacoThemeName(themeId: string, mode: Mode): string {
  return `wem-${themeId}-${mode}`
}

/** 当下 <html> 上某个令牌的值（含文件主题的内联覆盖） */
function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim()
}

/**
 * 把几层 CSS 颜色依次画到 1 像素画布上读回 #rrggbb：oklch 原样交给 canvas 换算，
 * 半透明令牌与底色的合成也交给它（Monaco 只收不透明 hex）。
 */
function drawColor(colors: string[]): string {
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = 1
  const context = canvas.getContext('2d')
  if (context === null) return '#000000'
  context.clearRect(0, 0, 1, 1)
  for (const color of colors) {
    context.fillStyle = color
    context.fillRect(0, 0, 1, 1)
  }
  const [red, green, blue] = context.getImageData(0, 0, 1, 1).data
  return `#${[red, green, blue].map((value) => value.toString(16).padStart(2, '0')).join('')}`
}

function token(name: string): string {
  return drawColor([cssVar(name)])
}

/** 半透明的令牌叠在不透明底色上 */
function blendedToken(top: string, base: string): string {
  return drawColor([cssVar(base), cssVar(top)])
}

/** 定义一个与应用令牌对齐的主题；令牌随主题与模式变化，每次切换都要重新取色再定义 */
function defineMonacoTheme(themeId: string, mode: Mode): string {
  const name = monacoThemeName(themeId, mode)
  /** Monaco 的规则前景色是 RRGGBB（不带 #） */
  const ruleColor = (tokenName: string): string => token(tokenName).slice(1)
  monaco.editor.defineTheme(name, {
    base: mode === 'dark' ? 'vs-dark' : 'vs',
    inherit: true,
    rules: [
      { token: 'keyword', foreground: ruleColor('--syntax-keyword') },
      { token: 'keyword.control', foreground: ruleColor('--syntax-keyword') },
      { token: 'tag', foreground: ruleColor('--syntax-keyword') },
      { token: 'string', foreground: ruleColor('--syntax-string') },
      { token: 'regexp', foreground: ruleColor('--syntax-string') },
      { token: 'number', foreground: ruleColor('--syntax-number') },
      { token: 'comment', foreground: ruleColor('--syntax-comment') },
      { token: 'variable', foreground: ruleColor('--syntax-variable') },
      { token: 'identifier', foreground: ruleColor('--syntax-variable') },
      { token: 'type', foreground: ruleColor('--syntax-type') },
      { token: 'type.identifier', foreground: ruleColor('--syntax-type') },
      { token: 'attribute.name', foreground: ruleColor('--syntax-property') },
      { token: 'property', foreground: ruleColor('--syntax-property') },
      { token: 'operator', foreground: ruleColor('--syntax-operator') },
      { token: 'delimiter', foreground: ruleColor('--syntax-operator') },
      { token: 'metatag', foreground: ruleColor('--syntax-meta') },
      { token: 'annotation', foreground: ruleColor('--syntax-meta') },
    ],
    colors: {
      'editor.background': token('--code-bg'),
      'editor.foreground': token('--foreground'),
      'editorLineNumber.foreground': token('--muted-foreground'),
      'editorLineNumber.activeForeground': token('--foreground'),
      'editor.lineHighlightBackground': blendedToken('--accent', '--code-bg'),
      'editor.selectionBackground': blendedToken('--selection', '--code-bg'),
      'editorIndentGuide.background1': token('--border'),
      'editorWidget.background': token('--surface-raised'),
      'editorWidget.border': token('--border'),
      'editorWidget.foreground': token('--foreground'),
      'scrollbarSlider.background': blendedToken('--scrollbar-thumb', '--code-bg'),
      'scrollbarSlider.hoverBackground': blendedToken('--scrollbar-thumb-hover', '--code-bg'),
    },
  })
  return name
}

/** 切换应用主题后调用：按当下的令牌重新定义并启用 */
export function applyMonacoTheme(themeId: string, mode: Mode): string {
  const name = defineMonacoTheme(themeId, mode)
  monaco.editor.setTheme(name)
  return name
}

// 模块加载时先按 html 上已挂的主题定义一遍：Editor 挂上时 setTheme 的名字必须已经存在
if (typeof document !== 'undefined') {
  const root = document.documentElement
  applyMonacoTheme(root.dataset['theme'] ?? 'wem', root.dataset['mode'] === 'dark' ? 'dark' : 'light')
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