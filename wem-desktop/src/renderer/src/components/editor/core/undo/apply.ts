/**
 * 把撤销栈弹出的一条应用到编辑器：正文条改一块；结构条先补发待发正文，再把整棵树换回去。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { findBlockById, flattenTree, updateBlockInTree } from '../BlockOperations'
import { syncBlockContent, focusBlock } from '../SelectionManager'
import type { UndoResult } from './UndoStack'

export interface UndoApplyContext {
  getTree: () => BlockNodeView[]
  setTreeSync: (updater: (prev: BlockNodeView[]) => BlockNodeView[]) => void
  cancelPendingSave: (blockId: string) => void
  /** 结构换树前把还没发出去的正文补发，不丢打字 */
  flushPendingSaves: () => void
  saveContent: (blockId: string, content: string) => void
  /** 把整棵树换成目标的样子，并让后端追上 */
  restoreTree: (target: BlockNodeView[]) => void
}

export function applyUndoResult(result: Exclude<UndoResult, null>, ctx: UndoApplyContext): void {
  if (result.type === 'content') {
    // 块已经被删了，这一条没法撤销
    if (!findBlockById(ctx.getTree(), result.blockId)) return
    ctx.cancelPendingSave(result.blockId)
    ctx.setTreeSync((prev) => updateBlockInTree(prev, result.blockId, { content: result.content }))
    syncBlockContent(result.blockId, result.content)
    focusBlock(result.blockId, result.content.length)
    ctx.saveContent(result.blockId, result.content)
    return
  }
  ctx.flushPendingSaves()
  ctx.restoreTree(result.tree)
  const focus =
    result.focusBlockId && findBlockById(result.tree, result.focusBlockId)
      ? result.focusBlockId
      : flattenTree(result.tree)[0]?.id
  if (focus) requestAnimationFrame(() => focusBlock(focus, 0))
}