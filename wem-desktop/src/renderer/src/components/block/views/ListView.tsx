import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { listOrdered } from '../../editor/core/node'
import type { BlockFeatures } from '../BlockView'
import { BlockTreeView, type BlockDecorator } from '../BlockTreeView'

/** 列表只是容器：有序还是无序、从几起数，在它身上；每一项是子块 */
export function ListView({ block, features, decorate }: { block: BlockNodeView; features: BlockFeatures; decorate?: BlockDecorator }) {
  const ordered = listOrdered(block)
  const start = typeof block.props.start === 'number' ? block.props.start : undefined
  const items = <BlockTreeView blocks={block.children ?? []} features={features} decorate={decorate} />
  return ordered ? (
    <ol className="wem-blocks-list" start={start}>
      {items}
    </ol>
  ) : (
    <ul className="wem-blocks-list">{items}</ul>
  )
}
