/**
 * 删掉一个空的列表项：删哪一块、光标落在哪。只看树，不碰界面和落盘，测试在这里盯光标的落点。
 *
 * 四种情形：
 * - 它是顶层列表里唯一的一项：整个列表换成空段落，光标在段落里（exit-list）；
 * - 它下面还有子列表：往前删是退一级，子块不能跟着丢（outdent）；
 * - 嵌套列表里唯一的一项：连同那个子列表一起删，光标落到装它的父项末尾；
 * - 其余：删掉它，往前删光标到前一块末尾（前面没有块就到后一块开头），往后删到后一块开头。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { findBlockById, findNextBlock, findPrevBlock, parentOf } from './BlockOperations.ts'

export type ListItemDeletePlan =
  | { kind: 'exit-list' }
  | { kind: 'outdent' }
  | { kind: 'delete'; gone: string; cursor: { blockId: string; offset: number } | null }

/** 要删掉一个列表项时，该发给后端的那个 ID：它是列表里唯一的一项时，空列表跟着一起删 */
function goneWithList(tree: BlockNodeView[], blockId: string): string {
  const parent = parentOf(tree, blockId)
  return parent?.type === 'list' && parent.children.length === 1 ? parent.id : blockId
}

export function planListItemDelete(tree: BlockNodeView[], blockId: string, direction: 'backward' | 'forward'): ListItemDeletePlan {
  const item = findBlockById(tree, blockId)
  if (!item || item.type !== 'list_item') return { kind: 'delete', gone: blockId, cursor: null }
  const list = parentOf(tree, blockId)
  if (!list || list.type !== 'list') return { kind: 'delete', gone: blockId, cursor: null }

  if (item.children.length > 0 && direction === 'backward') return { kind: 'outdent' }
  if (list.children.length === 1 && parentOf(tree, list.id)?.type !== 'list_item') return { kind: 'exit-list' }

  const previous = findPrevBlock(tree, blockId)
  const next = findNextBlock(tree, blockId)
  const anchor = direction === 'backward' ? previous ?? next : next ?? previous
  if (!anchor) return { kind: 'delete', gone: goneWithList(tree, blockId), cursor: null }
  // 落到前一块就是它的末尾，落到后一块就是它的开头：删掉的位置在哪，光标就在哪一侧的边上
  const atEnd = anchor === previous
  return { kind: 'delete', gone: goneWithList(tree, blockId), cursor: { blockId: anchor.id, offset: atEnd ? (anchor.content ?? '').length : 0 } }
}
