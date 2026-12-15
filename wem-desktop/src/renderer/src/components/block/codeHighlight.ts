/**
 * 代码高亮：highlight.js 的常用语言集，产出带 hljs 类名的 HTML 字符串。
 * 只读的代码块用它；可编辑的代码块在 CodeMirror 里用自己的高亮。
 * 语言不认识就原样转义，不猜。
 */
import hljs from 'highlight.js/lib/common'
import { escapeHtml } from '../editor/core/inlineMarkdown.ts'

export function highlightCode(code: string, language: string): string {
  if (language && hljs.getLanguage(language)) {
    return hljs.highlight(code, { language, ignoreIllegals: true }).value
  }
  return escapeHtml(code)
}
