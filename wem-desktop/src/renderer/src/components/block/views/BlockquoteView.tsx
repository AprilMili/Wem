import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { BlockFeatures } from '../BlockView'
import { BlockTreeView, type BlockDecorator } from '../BlockTreeView'
import { InlineText } from './InlineText'

/** 引用：段落都在子块里；编辑器建的引用块把正文直接放在块上，这里也画 */
export function BlockquoteView({ block, features, decorate }: { block: BlockNodeView; features: BlockFeatures; decorate?: BlockDecorator }) {
  const children = block.children ?? []
  return (
    <blockquote className="wem-blockquote">
      {block.content !== undefined && <InlineText as="div" markdown={block.content} />}
      {children.length > 0 && <BlockTreeView blocks={children} features={features} decorate={decorate} />}
    </blockquote>
  )
}