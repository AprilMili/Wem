/**
 * 一组块按顺序渲染。顶层的块树和嵌在列表项、引用里的子块都走这里，块的 ID 就是 React 的 key。
 *
 * decorate 给每一块包一层（对话里包的是 BlockActionLayer：悬浮动作与右键菜单）；嵌套的子块也包，
 * 所以列表项里的子块也有同样的悬浮反馈。没有 decorate 就是裸的块。
 */
import { cloneElement, isValidElement, memo, type ReactNode } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { BlockView, type BlockFeatures } from './BlockView'

export type BlockDecorator = (block: BlockNodeView, view: ReactNode) => ReactNode

export const BlockTreeView = memo(function BlockTreeView({
  blocks,
  features,
  decorate,
}: {
  blocks: BlockNodeView[]
  features: BlockFeatures
  decorate?: BlockDecorator
}) {
  return (
    <>
      {blocks.map((block) => {
        const view = <BlockView key={block.id} block={block} features={features} decorate={decorate} />
        if (!decorate) return view
        const wrapped = decorate(block, view)
        return isValidElement(wrapped) ? cloneElement(wrapped, { key: block.id }) : wrapped
      })}
    </>
  )
})
