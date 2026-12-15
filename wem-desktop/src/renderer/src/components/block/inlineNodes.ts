/**
 * 行内 Markdown 变成行内节点（InlineNode），渲染器再把它写成 HTML。
 *
 * 走的是 mdast（CommonMark + GFM + 公式），所以和编辑器自己那套按标记扫描的行内解析（inlineMarkdown.ts
 * 里的 parseInline）不是同一个解析器，但产出同一种节点、同一个 HTML 写法，样式因此是同一套。
 * 编辑器自家的 ==高亮== 和 ++下划线++ 这里不认，按原样文字显示。
 *
 * 解析块树（markdownToBlocks）时已经拿过每段的行内节点，那里顺手按正文记下来；渲染时同一串文字
 * 直接取，不再解析一遍。记下的只有最近的一些，满了就清。
 */
import type { PhrasingContent } from 'mdast'
import { isSafeHref, type InlineNode } from '../editor/core/inlineMarkdown.ts'
import { parseMarkdown, plainText } from './markdownToBlocks.ts'

const REMEMBERED_MAX = 4096
const remembered = new Map<string, InlineNode[]>()

function remember(markdown: string, nodes: InlineNode[]): InlineNode[] {
  if (remembered.size >= REMEMBERED_MAX) remembered.clear()
  remembered.set(markdown, nodes)
  return nodes
}

/** 一段行内 Markdown 的全部行内节点。空串给空数组 */
export function inlineNodesFrom(markdown: string): InlineNode[] {
  if (!markdown) return []
  const hit = remembered.get(markdown)
  if (hit) return hit
  return remember(
    markdown,
    parseMarkdown(markdown).children.flatMap((block) =>
      'children' in block ? toInlineNodes(block.children as PhrasingContent[]) : [],
    ),
  )
}

/** 块树解析时调用：这段行内节点就是这串 Markdown 的，先记下，渲染时省一次解析 */
export function rememberInline(markdown: string, nodes: readonly PhrasingContent[]): void {
  if (markdown) remember(markdown, toInlineNodes(nodes))
}

export function toInlineNodes(nodes: readonly PhrasingContent[]): InlineNode[] {
  return nodes.flatMap((node): InlineNode[] => {
    switch (node.type) {
      case 'text':
        return [{ type: 'text', text: node.value }]
      case 'strong':
        return [{ type: 'strong', children: toInlineNodes(node.children) }]
      case 'emphasis':
        return [{ type: 'em', children: toInlineNodes(node.children) }]
      case 'delete':
        return [{ type: 'del', children: toInlineNodes(node.children) }]
      case 'mark':
        return [{ type: 'mark', children: toInlineNodes(node.children) }]
      case 'inlineCode':
        return [{ type: 'code', text: node.value }]
      case 'inlineMath':
        return [{ type: 'math', text: node.value }]
      case 'break':
        return [{ type: 'break' }]
      case 'link':
        return isSafeHref(node.url)
          ? [{ type: 'link', href: node.url, children: toInlineNodes(node.children) }]
          : toInlineNodes(node.children)
      case 'image':
        return isSafeHref(node.url)
          ? [{ type: 'image', src: node.url, alt: node.alt ?? '' }]
          : [{ type: 'text', text: node.alt ?? '' }]
      case 'html':
        return isLineBreak(node.value) ? [{ type: 'break' }] : [{ type: 'text', text: node.value }]
      default:
        return [{ type: 'text', text: plainText(node) }]
    }
  })
}

function isLineBreak(html: string): boolean {
  return /^<br\s*\/?>$/i.test(html.trim())
}
