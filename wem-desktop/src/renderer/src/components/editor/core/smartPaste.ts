/**
 * 智能粘贴：把内核切好的块接在光标后面。
 *
 * 第一段是普通段落时并进当前块，其余的各成一块按顺序排在后面，光标后面没写完的文字
 * 挪到最后。界面先改，落盘排进编辑器的队列。Markdown 切成块在内核（blocks.from_markdown），
 * 这里只管落位。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { Position } from '@/api/generated/Position'
import * as api from '@/api/knowledge'
import type { CommandContext } from './Commands'
import { findBlockById, hostFor, insertAfter, updateBlockInTree } from './BlockOperations'
import { makeNode } from './node'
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

// ─── 执行 ────────────────────────────────────────────────────────

export interface SmartPasteParams {
  blockId: string
  /** 内核切好的块，连子块。 */
  blocks: BlockNodeView[]
}

/**
 * 把一段 Markdown 接在光标后面。第一段是普通段落时并进当前块，其余的各成一块。
 * 光标后面没写完的文字挪到最后，光标停在那里。
 */
export function executeSmartPaste(ctx: CommandContext, params: SmartPasteParams): void {
  const editable = findEditable(params.blockId)
  const block = findBlockById(ctx.getTree(), params.blockId)
  if (!editable || !block || params.blocks.length === 0) return

  const { before, after } = splitContentAtCursor(editable)
  // 这一块的正文由这里写：待发的那份取走，后端有没有它就看取没取到
  const unsent = ctx.takePendingSave(params.blockId) !== null

  const leading = params.blocks[0].type === 'paragraph' ? (params.blocks[0].content ?? '') : ''
  const content = before + leading
  const rest = params.blocks[0].type === 'paragraph' ? params.blocks.slice(1) : params.blocks
  const nodes = toNodes(rest)
  const tail = after.length > 0 ? makeNode('paragraph', { content: after }) : null
  // 新块都是段落这一类的：光标在列表项里时列表装不下段落，它们排在那个列表的后面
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
  // 顶层各块（连同光标后剩下的文字）排成一串：多块一次 blocks.insert_many，单块还是单插。
  // 整批一个位置：位置要在排进队列之前算好，send 轮到才跑，那时本地树和锚点已经变了
  const insertions = tail ? [...nodes, tail] : nodes
  if (insertions.length === 1) {
    const node = insertions[0]!
    const at: Position = { parent: host.parent, after: host.anchor }
    ctx.commit(`insert:${node.id}`, (version) =>
      api.insertBlock(ctx.workspace, ctx.documentId, at, node, version),
    )
  } else if (insertions.length > 1) {
    const at: Position = { parent: host.parent, after: host.anchor }
    ctx.commit(`insert-many:${insertions.length}`, (version) =>
      api.insertManyBlocks(ctx.workspace, ctx.documentId, version, at, insertions),
    )
  }

  const last = tail?.id ?? nodes.at(-1)?.id ?? params.blockId
  requestAnimationFrame(() => focusBlock(last, 0))
}
