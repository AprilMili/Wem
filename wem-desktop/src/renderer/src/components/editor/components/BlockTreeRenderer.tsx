import { memo, useMemo } from 'react'
import type { BlockNodeView } from '@/types/knowledge'
import { EditableLayerProvider } from '@/components/block/EditableLayer'
import type { BlockRendererProps } from '../core/types'
import { BlockContainer } from './BlockContainer'

/**
 * 递归渲染 BlockNodeView[] 物理树
 *
 * 编辑器是块渲染器的 EditableLayer：改内容的回调从这里注入下去，代码块和表格交给 BlockView
 * 按 editing 能力画（见 docs/06-clients/desktop/05-block-renderer.md）。
 */
const BlockTreeRenderer = memo(function BlockTreeRenderer({
  blocks,
  readonly,
  placeholder,
  onContentChange,
  onAction,
  ...props
}: { blocks: BlockNodeView[] } & BlockRendererProps) {
  const layer = useMemo(
    () => ({ readonly, placeholder, onContentChange, onAction }),
    [readonly, placeholder, onContentChange, onAction],
  )
  return (
    <div className="wem-block-tree">
      <EditableLayerProvider layer={layer}>
        {blocks.map((block) => (
          <BlockContainer key={block.id} block={block} {...layer} {...props} />
        ))}
      </EditableLayerProvider>
    </div>
  )
})

export { BlockTreeRenderer }
