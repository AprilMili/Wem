/**
 * 一段行内 Markdown 画成 HTML。节点用编辑器那份写法写成字符串；带行内公式时挂上 DOM 之后再交给 KaTeX。
 * 链接画成真正的 a：这里是只读的，没有浏览器给 contentEditable 的那套链接工具条的问题。
 *
 * 多数段落没有公式，这条快路径不挂任何 hook；有公式的才走带 ref 和 effect 的那个。
 */
import { createElement, useEffect, useRef } from 'react'
import { renderMathInElement } from '../../editor/core/InlineParser'
import { renderInlineHtml } from '../../editor/core/inlineMarkdown'
import { inlineNodesFrom } from '../inlineNodes'

type Tag = 'div' | 'span' | 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6'

export function InlineText({ as = 'div', markdown, className }: { as?: Tag; markdown: string; className?: string }) {
  const html = renderInlineHtml(inlineNodesFrom(markdown), 'anchor')
  if (!html.includes('inline-math')) return createElement(as, { className, dangerouslySetInnerHTML: { __html: html } })
  return createElement(InlineTextWithMath, { as, className, html })
}

function InlineTextWithMath({ as, className, html }: { as: Tag; className?: string; html: string }) {
  const ref = useRef<HTMLElement>(null)
  useEffect(() => {
    if (ref.current) renderMathInElement(ref.current)
  }, [html])
  return createElement(as, { ref, className, dangerouslySetInnerHTML: { __html: html } })
}
