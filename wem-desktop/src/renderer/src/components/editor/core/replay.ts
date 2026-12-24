/**
 * 把当前的树变成另一棵树，后端要依次做哪几步。
 *
 * 撤销、重做靠它：界面已经换成了目标的样子，这里算出让落盘追上界面的步骤。
 * 顺序是先删、再改、再插、最后挪。每一步的位置都按前面几步做完之后的树来算，
 * 所以后端照着做的时候锚点都在。算不出来交回 null，调用方什么都别发。
 */
import type { BlockChange } from '@/api/generated/BlockChange'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { Position } from '@/api/generated/Position'
import {
  findBlockById,
  flattenTree,
  moveSubtree,
  placeNode,
  removeBlock,
  updateBlockInTree,
} from './BlockOperations'
import { canHold, indexTree } from './node'
import { equalValue } from './equal'

export type ReplayStep =
  | { kind: 'delete'; blockId: string }
  | { kind: 'update'; blockId: string; change: BlockChange }
  | { kind: 'insert'; at: Position; block: BlockNodeView }
  | { kind: 'move'; blockId: string; to: Position }

export function planReplay(current: BlockNodeView[], target: BlockNodeView[]): ReplayStep[] | null {
  const steps: ReplayStep[] = []
  let sim = current
  const wanted = indexTree(target)
  const had = indexTree(current)

  // 删：目标里没有的块。只删最上面的那个，子块跟着它走
  for (const block of flattenTree(current)) {
    if (wanted.node(block.id)) continue
    const parent = had.parent(block.id)
    if (parent && !wanted.node(parent.id)) continue
    steps.push({ kind: 'delete', blockId: block.id })
    sim = removeBlock(sim, block.id)
  }

  // 改：两边都有的块，类型、正文、引用、属性哪里不一样改哪里
  for (const block of flattenTree(target)) {
    if (!had.node(block.id)) continue
    const have = findBlockById(sim, block.id)
    if (!have) continue

    const change: BlockChange = {}
    const setProps: Record<string, unknown> = {}
    const removeProps: string[] = []
    if (have.type !== block.type) {
      // 换了类型之后装不下留着的子块，后端会拒绝这一步，整个计划作废
      const asNewType = { ...have, type: block.type }
      if (!block.children.every((child) => canHold(asNewType, child.type))) return null
      change.block_type = block.type
    }
    if ((have.content ?? null) !== (block.content ?? null)) change.content = block.content ?? null
    if ((have.ref ?? null) !== (block.ref ?? null)) change.reference = block.ref ?? null
    for (const [key, value] of Object.entries(block.props)) {
      if (!equalValue(have.props[key], value)) setProps[key] = value
    }
    for (const key of Object.keys(have.props)) {
      if (!(key in block.props)) removeProps.push(key)
    }

    // 有才放进改动里，没有的键不发
    if (Object.keys(setProps).length > 0) change.set_props = setProps
    if (removeProps.length > 0) change.remove_props = removeProps
    if (Object.keys(change).length === 0) continue
    steps.push({ kind: 'update', blockId: block.id, change })
    sim = updateBlockInTree(sim, block.id, {
      type: block.type,
      content: block.content,
      ref: block.ref,
      props: { ...block.props },
    })
  }

  // 插：目标里新出现的块。父块排在子块前面，所以轮到一个块时它的父块已经在位
  for (const block of flattenTree(target)) {
    if (had.node(block.id)) continue
    const parent = wanted.parent(block.id)
    const siblings = parent ? parent.children : target
    const index = siblings.findIndex((sibling) => sibling.id === block.id)
    // 锚点必须是这个父块现在就有的孩子：先看目标里的前一个兄弟，不行再看后面的
    const siblingsNow = parent ? (findBlockById(sim, parent.id)?.children ?? []) : sim
    const previousAnchor =
      index > 0 && siblingsNow.some((sibling) => sibling.id === siblings[index - 1].id)
        ? siblings[index - 1].id
        : undefined
    const nextAnchor = siblings
      .slice(index + 1)
      .find((sibling) => siblingsNow.some((now) => now.id === sibling.id))?.id

    const at: Position = { parent: parent?.id, after: previousAnchor, before: nextAnchor }
    const node: BlockNodeView = { ...block, children: [] }
    const placed = placeNode(sim, node, at)
    if (!placed) return null
    sim = placed
    steps.push({ kind: 'insert', at, block: node })
  }

  // 挪：两边都有的块，父块不一样、或者同一层里的先后不一样的，挪到位
  const groups: Array<{ parent: BlockNodeView | null; children: BlockNodeView[] }> = [
    { parent: null, children: target },
  ]
  for (const block of flattenTree(target)) {
    if (block.children.length > 0) groups.push({ parent: block, children: block.children })
  }
  for (const { parent, children } of groups) {
    // 索引树要翻整棵树：只在真挪了一步之后重建；没挪的块按着上一份查就行
    let now = indexTree(sim)
    for (let index = 0; index < children.length; index++) {
      if (!now.node(children[index].id)) return null
      const siblingsNow = parent ? (now.node(parent.id)?.children ?? []) : sim
      const position = siblingsNow.findIndex((sibling) => sibling.id === children[index].id)
      const previous = index > 0 ? children[index - 1] : undefined

      let to: Position | null = null
      const parentNow = now.parent(children[index].id)?.id ?? null
      const parentWanted = parent?.id ?? null
      if (parentNow !== parentWanted) {
        to = previous
          ? { parent: parent?.id, after: previous.id }
          : { parent: parent?.id, before: siblingsNow[0]?.id }
      } else if (previous) {
        if (siblingsNow.findIndex((sibling) => sibling.id === previous.id) > position) {
          to = { parent: parent?.id, after: previous.id }
        }
      } else {
        // 它该排第一，前面却站着同层的兄弟
        const ahead = siblingsNow
          .slice(0, position)
          .find((sibling) => children.some((child) => child.id === sibling.id))
        if (ahead) to = { parent: parent?.id, before: ahead.id }
      }
      if (!to) continue

      const moved = moveSubtree(sim, children[index].id, to)
      if (!moved) return null
      sim = moved
      now = indexTree(sim)
      steps.push({ kind: 'move', blockId: children[index].id, to })
    }
  }

  // 算完必须和目标一模一样，不然是这里的错，不能发给后端
  return equalValue(sim, target) ? steps : null
}
