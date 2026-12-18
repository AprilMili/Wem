/**
 * Markdown 正文变成 wemd 的块树。对话里助手的一段话先过这里，再交给 BlockView。
 *
 * 解析用 mdast（CommonMark + GFM + 公式 + ==高亮==），这里只做 mdast → BlockNodeView 的搬运：文本块的正文是
 * 行内 Markdown，由 mdast-util-to-markdown 写回；表格整张写回 GFM 表格源码，表格块自己拆格子。
 * 块的 ID 由它在原文里的偏移决定：同一段文字解析多少次都是同一批 ID，流式追加只改尾块。
 * 解析的副产物有两样留给对话用：每块在原文里的源码（复制用）和它所属的顶层块（块级选中按顶层块算）。
 */
import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown, gfmToMarkdown } from 'mdast-util-gfm'
import { mathFromMarkdown, mathToMarkdown } from 'mdast-util-math'
import { toMarkdown } from 'mdast-util-to-markdown'
import { gfm } from 'micromark-extension-gfm'
import { pandocMark } from 'micromark-extension-mark'
import { math } from 'micromark-extension-math'
import type { BlockContent, ListItem, Node as MdastNode, PhrasingContent, Root, RootContent } from 'mdast'
import type { BlockNodeView, BlockType } from '@/types/knowledge'
import { isSafeHref } from '../editor/core/inlineMarkdown.ts'
import { markFromMarkdown, markToMarkdown } from './markExtension.ts'
import { rememberInline } from './inlineNodes.ts'

// ─── 解析 ────────────────────────────────────────────────────────

// 扩展对象是配置，建一次反复用：每次调用都新建会让解析慢一截
const MARKDOWN_EXTENSIONS = { extensions: [gfm(), math(), pandocMark()], mdastExtensions: [gfmFromMarkdown(), mathFromMarkdown(), markFromMarkdown] }
const INLINE_EXTENSIONS = { extensions: [gfmToMarkdown(), mathToMarkdown(), markToMarkdown] }
const TABLE_EXTENSIONS = { extensions: [gfmToMarkdown()] }

/** GFM 表格、任务列表、删除线、自动链接，加 $$ 公式块、$ 行内公式和 ==高亮== */
export function parseMarkdown(text: string): Root {
  return fromMarkdown(text, MARKDOWN_EXTENSIONS)
}

export function markdownToBlocks(text: string): BlockNodeView[] {
  const root = parseMarkdown(text)
  return root.children.map((node, index) => {
    const block = toBlock(node, `b${node.position?.start.offset ?? index}`, text)
    rememberRoot(block, block)
    return block
  })
}

/**
 * 一段粘贴文本要不要拆成块：含块级结构才拆，单段的留着走行内粘贴。
 *
 * 判据是解析结果里有没有非段落块，不另写一套行扫描：两套「什么算块」的规则迟早对不上，
 * 粘贴看到的形状就和渲染看到的不是同一份。单行一律不拆——粘贴一行 `# 标题` 是往当前块
 * 里写字，不是造一个标题块。
 */
export function isMultiBlockMarkdown(text: string): boolean {
  if (!text.includes('\n')) return false
  return parseMarkdown(text).children.some((node) => node.type !== 'paragraph')
}

// ─── mdast 的块 → BlockNodeView ─────────────────────────────────────

function toBlock(node: RootContent, id: string, text: string): BlockNodeView {
  const block = blockOf(node, id, text)
  sources.set(block, sourceOf(text, node))
  return block
}

/** 节点在原文里占的那一段；没有位置信息的给空串 */
function sourceOf(text: string, node: MdastNode): string {
  const position = node.position
  if (!position) return ''
  return text.slice(position.start.offset ?? 0, position.end.offset ?? text.length)
}

function blockOf(node: RootContent, id: string, text: string): BlockNodeView {
  switch (node.type) {
    case 'paragraph': {
      const image = soleImage(node)
      return image ? imageBlock(id, image) : textBlock(id, 'paragraph', inlineMarkdown(node.children))
    }
    case 'heading':
      return { ...textBlock(id, 'heading', inlineMarkdown(node.children)), props: { level: node.depth } }
    case 'code':
      return { ...textBlock(id, 'code_block', node.value), props: node.lang ? { language: node.lang } : {} }
    case 'math':
      return textBlock(id, 'math_block', node.value)
    case 'thematicBreak':
      return bareBlock(id, 'thematic_break')
    case 'blockquote':
      return containerBlock(id, 'blockquote', node.children, text)
    case 'list':
      return listBlock(id, node, text)
    case 'table':
      // 格子的行内节点顺手记下（见 inlineNodes），渲染时省一次解析
      for (const row of node.children) for (const cell of row.children) inlineMarkdown(cell.children)
      return textBlock(id, 'table', toMarkdown(node, TABLE_EXTENSIONS).trimEnd())
    case 'html':
      // 原样留下，渲染时按行内 Markdown 解析：标签当文字显示，不执行
      return textBlock(id, 'paragraph', node.value)
    default:
      return textBlock(id, 'paragraph', plainText(node))
  }
}

function textBlock(id: string, type: BlockType, content: string): BlockNodeView {
  return { id, type, content, props: {}, children: [] }
}

function bareBlock(id: string, type: BlockType): BlockNodeView {
  return { id, type, props: {}, children: [] }
}

/** 装子块的块（引用）：段落都在子块里。后端的规则不许引用块自己带正文 */
function containerBlock(id: string, type: BlockType, children: readonly RootContent[], text: string): BlockNodeView {
  return { id, type, props: {}, children: children.map((child, index) => toBlock(child, `${id}-${index}`, text)) }
}

function listBlock(id: string, node: Extract<BlockContent, { type: 'list' }>, text: string): BlockNodeView {
  const props: Record<string, unknown> = { ordered: node.ordered }
  if (node.ordered && node.start !== 1) props.start = node.start
  return { id, type: 'list', props, children: node.children.map((item, index) => listItemBlock(`${id}-${index}`, item, text)) }
}

/** 列表项：第一段是它自己的正文，其余的段落和嵌套列表是它的子块 */
function listItemBlock(id: string, item: ListItem, text: string): BlockNodeView {
  const first = item.children[0]
  const own = first?.type === 'paragraph' ? first : null
  const rest = own ? item.children.slice(1) : item.children
  const props: Record<string, unknown> = {}
  if (item.checked != null) props.checked = item.checked
  const block: BlockNodeView = {
    id,
    type: 'list_item',
    ...(own ? { content: inlineMarkdown(own.children) } : {}),
    props,
    children: rest.map((child, index) => toBlock(child, `${id}-${index}`, text)),
  }
  sources.set(block, sourceOf(text, item))
  return block
}

/** 一段只有一张图：变成图片块。地址不在白名单里的不成块，按普通段落留下 */
function soleImage(paragraph: Extract<BlockContent, { type: 'paragraph' }>): Extract<PhrasingContent, { type: 'image' }> | null {
  const content = paragraph.children.filter((child) => child.type !== 'text' || child.value.trim() !== '')
  if (content.length !== 1 || content[0].type !== 'image') return null
  return isSafeHref(content[0].url) ? content[0] : null
}

function imageBlock(id: string, image: Extract<PhrasingContent, { type: 'image' }>): BlockNodeView {
  return { id, type: 'image', ref: image.url, props: image.alt ? { caption: image.alt } : {}, children: [] }
}

// ─── 行内 ────────────────────────────────────────────────────────

/** 一串行内节点写回行内 Markdown：文本块的正文就是它 */
export function inlineMarkdown(children: readonly PhrasingContent[]): string {
  if (children.length === 0) return ''
  const markdown = toMarkdown({ type: 'paragraph', children: [...children] }, INLINE_EXTENSIONS).trimEnd()
  rememberInline(markdown, children)
  return markdown
}

/** 没有结构的东西只剩文字 */
export function plainText(node: RootContent | PhrasingContent): string {
  if ('value' in node && typeof node.value === 'string') return node.value
  if ('alt' in node && typeof node.alt === 'string') return node.alt
  if ('children' in node && Array.isArray(node.children)) return node.children.map((child) => plainText(child as RootContent | PhrasingContent)).join('')
  return ''
}

// ─── 解析的副产物 ────────────────────────────────────────────────

const sources = new WeakMap<BlockNodeView, string>()
const roots = new WeakMap<BlockNodeView, BlockNodeView>()

/** 这一块在原文里的 Markdown，解析时按位置切下来的；嵌套块也有。不是 markdownToBlocks 来的块没有 */
export function blockSource(block: BlockNodeView): string | undefined {
  return sources.get(block)
}

/** 这一块所属的顶层块：顶层块是自己，嵌套块是装它的那一块。对话里的块级选中按它算 */
export function rootBlockOf(block: BlockNodeView): BlockNodeView {
  return roots.get(block) ?? block
}

function rememberRoot(block: BlockNodeView, root: BlockNodeView): void {
  roots.set(block, root)
  for (const child of block.children) rememberRoot(child, root)
}
