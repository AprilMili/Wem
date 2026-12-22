import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { BlockFeatures } from '../BlockView'
import { BlockTreeView, type BlockDecorator } from '../BlockTreeView'
import { InlineText } from './InlineText'

/**
 * 列表项的复选框、正文和嵌套列表。装它们的 li 由 BlockActionLayer 画（as="li"）：
 * 标记画在 li 的盒子外面，块级选中的底色铺在 li 上碰不到它。
 */
export function ListItemView({ block, features, decorate }: { block: BlockNodeView; features: BlockFeatures; decorate?: BlockDecorator }) {
  const children = block.children ?? []
  return (
    <>
      {typeof block.props.checked === 'boolean' && (
        <input className="wem-blocks-task" type="checkbox" checked={block.props.checked} disabled readOnly />
      )}
      {block.content !== undefined && <InlineText as="span" markdown={block.content} />}
      {children.length > 0 && <BlockTreeView blocks={children} features={features} decorate={decorate} />}
    </>
  )
}
