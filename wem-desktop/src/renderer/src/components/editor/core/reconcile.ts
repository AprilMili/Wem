/**
 * 把后端新拿来的一棵树和手里的旧树合起来：值一样的地方沿用旧树的对象，只有变了的地方是新对象。
 *
 * 为什么要：别处改了这篇文档，前端重新拿到的是整棵新树（全是新对象）。直接换上去，每个块的
 * block 身份都变了，React 的 memo 一个都兜不住，整篇两千块全部重画。而实际上一次存盘通常只动了
 * 一块：按 id 找到旧块、值一样就沿用旧对象和旧的子数组，其余的地方保持原样。
 *
 * 结果是和 next 深相等的一棵树；旧树里没变的子树（数组和块）在结果里还是原来的引用。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { equalValue } from './equal'

export function reconcileTrees(prev: BlockNodeView[], next: BlockNodeView[]): BlockNodeView[] {
  return reconcileChildren(prev, next)
}

function reconcileChildren(prev: BlockNodeView[], next: BlockNodeView[]): BlockNodeView[] {
  if (next.length === 0) return prev.length === 0 ? prev : next
  if (prev.length === 0) return next
  const prevById = new Map<string, BlockNodeView>()
  for (const block of prev) prevById.set(block.id, block)
  const out: BlockNodeView[] = new Array(next.length)
  // 每个位置都还是旧数组里那一个块（id、值、子块全没变）时沿用旧数组，父块才认得出「我这层没动」
  let sameAsPrev = prev.length === next.length
  for (let index = 0; index < next.length; index++) {
    const reconciled = reconcileNode(prevById.get(next[index]!.id), next[index]!)
    out[index] = reconciled
    if (sameAsPrev && prev[index] !== reconciled) sameAsPrev = false
  }
  return sameAsPrev ? prev : out
}

function reconcileNode(prev: BlockNodeView | undefined, next: BlockNodeView): BlockNodeView {
  if (prev === undefined) return next
  const children = reconcileChildren(prev.children, next.children)
  const same =
    prev.type === next.type &&
    (prev.content ?? null) === (next.content ?? null) &&
    (prev.ref ?? null) === (next.ref ?? null) &&
    equalValue(prev.props, next.props)
  if (same && children === prev.children) return prev
  return { ...next, children }
}