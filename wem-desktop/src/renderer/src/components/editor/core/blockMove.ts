/**
 * 块上下移动（Ctrl+Shift+↑/↓）：和谁换位，还是挪进前/后一个列表项的子列表。只看树。
 *
 * 规则照 SiYuan 的 moveToUp / moveToDown：
 * - 嵌套子列表的首项往上、尾项往下 → 挪进外层前/后一个兄弟项的子列表（没有就新建一个）；
 *   外层没有那个兄弟就不动。
 * - 顶层列表的首项往上、尾项往下 → 不动（列表之外没有可落的地方，和 SiYuan 一样）。
 * - 嵌套子列表本身当成它的项一起挪。
 * - 其余的块和同层的兄弟换位；没有兄弟就不动。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { findBlockById, parentOf } from './BlockOperations.ts'

export type BlockMoveDirection = 'up' | 'down'

export type BlockMovePlan =
  | { kind: 'none' }
  | { kind: 'swap'; blockId: string; anchorId: string; parent: string | undefined; after: boolean }
  | {
      kind: 'into'
      blockIds: string[]
      siblingId: string
      /** 兄弟项末尾已有的子列表；null 表示要在兄弟项下面新建一个 */
      existingListId: string | null
      props: Record<string, unknown>
      /** 挪进兄弟项子列表的末尾（往上挪）还是开头（往下挪） */
      position: 'end' | 'start'
      /** 挪的是整个子列表时，那个子列表自己的 id：项搬空后它要跟着删掉 */
      sourceListId?: string
    }

export function planBlockMove(
  tree: BlockNodeView[],
  blockId: string,
  direction: BlockMoveDirection,
): BlockMovePlan {
  const block = findBlockById(tree, blockId)
  if (!block) return { kind: 'none' }
  const parent = parentOf(tree, blockId)

  // 列表项、或者挂在列表项下面的子列表：到了所在列表这一头的边，就看外层项的前/后兄弟
  const asListItems =
    block.type === 'list_item' && parent?.type === 'list'
      ? { list: parent, itemIds: [blockId], edge: isAtEdge(parent, blockId, direction) }
      : block.type === 'list' && parent?.type === 'list_item'
        ? { list: block, itemIds: block.children.map((child) => child.id), edge: true }
        : null
  if (asListItems) {
    const outerItem = parentOf(tree, asListItems.list.id)
    if (!asListItems.edge) {
      // 列表中间的项：和同层兄弟换位
      return swapWithSibling(asListItems.list, blockId, direction)
    }
    if (outerItem?.type !== 'list_item') return { kind: 'none' } // 顶层列表的首/尾项：不动
    const outerList = parentOf(tree, outerItem.id)
    if (!outerList || outerList.type !== 'list') return { kind: 'none' }
    const index = outerList.children.findIndex((child) => child.id === outerItem.id)
    const sibling = outerList.children[direction === 'up' ? index - 1 : index + 1]
    if (sibling?.type !== 'list_item') return { kind: 'none' }
    const tail = sibling.children[sibling.children.length - 1]
    return {
      kind: 'into',
      blockIds: asListItems.itemIds,
      siblingId: sibling.id,
      existingListId: tail?.type === 'list' ? tail.id : null,
      props: { ...asListItems.list.props },
      position: direction === 'up' ? 'end' : 'start',
      ...(block.type === 'list' ? { sourceListId: blockId } : {}),
    }
  }

  const siblings = parent?.children ?? tree
  return swapWithSibling({ id: '', type: 'list', props: {}, children: siblings }, blockId, direction)
}

function isAtEdge(list: BlockNodeView, blockId: string, direction: BlockMoveDirection): boolean {
  const index = list.children.findIndex((child) => child.id === blockId)
  return direction === 'up' ? index === 0 : index === list.children.length - 1
}

function swapWithSibling(list: BlockNodeView, blockId: string, direction: BlockMoveDirection): BlockMovePlan {
  const index = list.children.findIndex((child) => child.id === blockId)
  const sibling = list.children[direction === 'up' ? index - 1 : index + 1]
  if (!sibling) return { kind: 'none' }
  const parentId = list.id === '' ? undefined : list.id
  return { kind: 'swap', blockId, anchorId: sibling.id, parent: parentId, after: direction === 'down' }
}
