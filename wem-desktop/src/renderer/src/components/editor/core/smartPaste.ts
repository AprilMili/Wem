/**
 * 智能粘贴：把剪贴板里的 Markdown 解析成块，接在光标后面。
 *
 * 第一段是普通段落时并进当前块，其余的各成一块按顺序排在后面，光标后面没写完的文字
 * 挪到最后。界面先改，落盘排进编辑器的队列。切成块的那份解析在 components/block，
 * 与对话渲染同一份——粘贴看到什么形状，画出来就是什么形状。
 */
import type { BlockNodeView, BlockType } from '@/types/knowledge'
import * as api from '@/api/knowledge'
import { markdownToBlocks } from '@/components/block/markdownToBlocks'
import type { CommandContext } from './Commands'
import { findBlockById, insertAfter, parentOf, updateBlockInTree } from './BlockOperations'
import { canHold, makeNode } from './node'
import {
  focusBlock,
  findEditable,
  splitContentAtCursor,
  syncBlockContent,
} from './SelectionManager'

// ─── 解析结果变成块 ────────────────────────────────────────────

/**
 * 把解析出来的块变成真正的块：带着子块，ID 都是新的。
 * 解析给的 ID 只是块在原文里的偏移，两次粘贴会撞，所以一个都不能沿用。
 */
function toNodes(parsed: BlockNodeView[]): BlockNodeView[] {
  return parsed.map((block) => ({
    ...makeNode(block.type, { content: block.content, ref: block.ref, props: block.props }),
    children: toNodes(block.children),
  }))
}

/**
 * 往上找到能装这种块的那一层。光标在列表项里粘贴段落时，列表装不下段落，
 * 段落要排在那个列表的后面。
 */
function hostFor(
  tree: BlockNodeView[],
  blockId: string,
  type: BlockType,
): { anchor: string; parent: string | undefined } {
  let anchor = blockId
  for (let parent = parentOf(tree, anchor); parent && !canHold(parent, type); ) {
    anchor = parent.id
    parent = parentOf(tree, anchor)
  }
  return { anchor, parent: parentOf(tree, anchor)?.id }
}

// ─── 执行 ──────────────────────────────────────────────────────

export interface SmartPasteParams {
  blockId: string
  text: string
}

/**
 * 把一段 Markdown 接在光标后面。第一段是普通段落时并进当前块，其余的各成一块。
 * 光标后面没写完的文字挪到最后，光标停在那里。
 */
export function executeSmartPaste(ctx: CommandContext, params: SmartPasteParams): void {
  const editable = findEditable(params.blockId)
  const block = findBlockById(ctx.getTree(), params.blockId)
  if (!editable || !block) return

  const parsed = markdownToBlocks(params.text)
  if (parsed.length === 0) return

  const { before, after } = splitContentAtCursor(editable)
  // 这一块的正文由这里写：待发的那份取走，后端有没有它就看取没取到
  const unsent = ctx.takePendingSave(params.blockId) !== null

  const leading = parsed[0].type === 'paragraph' ? (parsed[0].content ?? '') : ''
  const content = before + leading
  const rest = parsed[0].type === 'paragraph' ? parsed.slice(1) : parsed
  const nodes = toNodes(rest)
  const tail = after.length > 0 ? makeNode('paragraph', { content: after }) : null
  // 新块都是段落这一类的，找一个装得下它们的位置
  const host = hostFor(ctx.getTree(), params.blockId, 'paragraph')

  ctx.setTreeSync((prev) => {
    let next = updateBlockInTree(prev, params.blockId, { content })
    let anchor = host.anchor
    for (const node of nodes) {
      next = insertAfter(next, anchor, node)
      anchor = node.id
    }
    if (tail) next = insertAfter(next, anchor, tail)
    return next
  })
  syncBlockContent(params.blockId, content)

  if (unsent || content !== (block.content ?? '')) {
    ctx.commit(`update:${params.blockId}`, (version) =>
      api.updateBlock(ctx.workspace, ctx.documentId, params.blockId, { content }, version),
    )
  }
  // 顶层各块按先后串起来。嵌套的子块随它的父块一次插进去
  let anchor = host.anchor
  for (const node of nodes) {
    ctx.commit(`insert:${node.id}`, (version) =>
      api.insertBlock(ctx.workspace, ctx.documentId, { parent: host.parent, after: anchor }, node, version),
    )
    anchor = node.id
  }
  if (tail) {
    ctx.commit(`insert:${tail.id}`, (version) =>
      api.insertBlock(ctx.workspace, ctx.documentId, { parent: host.parent, after: anchor }, tail, version),
    )
  }

  const last = tail?.id ?? nodes.at(-1)?.id ?? params.blockId
  requestAnimationFrame(() => focusBlock(last, 0))
}
