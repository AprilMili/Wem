/**
 * 对话里只读块的块级选中：选中的单位是顶层块，不是字符。
 *
 * 选区记成两个下标（锚点和当前端点），中间的顶层块都算选中；复制时把这些块在原文里的 Markdown
 * 用空行接起来。没有选中时复制整条回复。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { blockSource } from '../block/markdownToBlocks.ts'

export interface BlockSelection {
  /** 按下鼠标的那块（Shift+单击时不动） */
  anchor: number
  /** 选区的另一端：拖到哪、Shift+单击到哪 */
  extent: number
}

/** 选中的是下标 a 到 b 之间（含两头）的顶层块 */
export function rangeIndices(a: number, b: number): [number, number] {
  return [Math.min(a, b), Math.max(a, b)]
}

export function selectedBlocks(blocks: BlockNodeView[], selection: BlockSelection | null): BlockNodeView[] {
  if (!selection) return []
  const [from, to] = rangeIndices(selection.anchor, selection.extent)
  return blocks.slice(from, to + 1)
}

/** 选中块的 Markdown 源码，多块用空行接；一块都没选给整条回复 */
export function markdownOfSelection(blocks: BlockNodeView[], selection: BlockSelection | null, wholeReply: string): string {
  const chosen = selectedBlocks(blocks, selection)
  if (chosen.length === 0) return wholeReply
  return chosen.map((block) => blockSource(block) ?? block.content ?? '').join('\n\n')
}
