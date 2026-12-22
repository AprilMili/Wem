/**
 * 列表项的缩进（Tab）和反缩进（Shift+Tab）：降/升到哪、新建还是并进去。只看树，不碰界面和落盘。
 *
 * 选中的项必须都在同一个列表里、连成一段（跨列表的选区不缩）。规则照 SiYuan 的 listIndent / listOutdent：
 * - 降级：第一项没有上一项可挂，不缩；上一项的最后一个子块已经是子列表，就并进那个子列表；
 *   否则在上一项下面新建一个子列表（有序无序跟着原来的列表）。
 * - 升级：列表在某个列表项里（嵌套）→ 选中项一起挪到那个列表项的后面；
 *   列表在顶层 → 各是一条，交给退出列表（项变段落）。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { findBlockById, parentOf } from './BlockOperations.ts'

export type ListIndentPlan =
  | { kind: 'none' }
  | { kind: 'join'; listId: string; itemIds: string[] }
  | { kind: 'create'; previousId: string; props: Record<string, unknown>; itemIds: string[] }

export type ListOutdentPlan =
  | { kind: 'none' }
  | { kind: 'lift'; itemIds: string[]; afterId: string; parent: string | undefined }
  | { kind: 'exit'; itemIds: string[] }

/** 选中的块都在同一个列表里、连成一段，按列表里的顺序排好交回来 */
function itemsOfOneList(tree: BlockNodeView[], blockIds: readonly string[]): { list: BlockNodeView; items: BlockNodeView[] } | null {
  if (blockIds.length === 0 || new Set(blockIds).size !== blockIds.length) return null
  const nodes = blockIds.map((id) => findBlockById(tree, id))
  if (nodes.some((node) => !node || node.type !== 'list_item')) return null
  const list = parentOf(tree, blockIds[0])
  if (!list || list.type !== 'list') return null
  if (blockIds.some((id) => parentOf(tree, id)?.id !== list.id)) return null
  const order = list.children.map((child) => child.id)
  const indices = blockIds.map((id) => order.indexOf(id)).sort((a, b) => a - b)
  if (indices.some((index, k) => index < 0 || (k > 0 && index !== indices[k - 1] + 1))) return null
  return { list, items: indices.map((index) => list.children[index]) }
}

export function planListItemIndent(tree: BlockNodeView[], blockIds: readonly string[]): ListIndentPlan {
  const found = itemsOfOneList(tree, blockIds)
  if (!found) return { kind: 'none' }
  const order = found.list.children.map((child) => child.id)
  const first = Math.min(...found.items.map((item) => order.indexOf(item.id)))
  if (first <= 0) return { kind: 'none' }
  const previous = found.list.children[first - 1]
  const lastChild = previous.children[previous.children.length - 1]
  const itemIds = found.items.map((item) => item.id)
  if (lastChild?.type === 'list') return { kind: 'join', listId: lastChild.id, itemIds }
  return {
    kind: 'create',
    previousId: previous.id,
    props: { ordered: found.list.props.ordered === true },
    itemIds,
  }
}

export function planListItemOutdent(tree: BlockNodeView[], blockIds: readonly string[]): ListOutdentPlan {
  const found = itemsOfOneList(tree, blockIds)
  if (!found) return { kind: 'none' }
  const itemIds = found.items.map((item) => item.id)
  const outer = parentOf(tree, found.list.id)
  if (outer?.type === 'list_item') {
    return { kind: 'lift', itemIds, afterId: outer.id, parent: parentOf(tree, outer.id)?.id }
  }
  return { kind: 'exit', itemIds }
}
