/**
 * RegionTree — 递归渲染分割树
 *
 * 每个 split 节点是一个（可拖的）分隔组，每个叶子是一个区。方向、比例都在模型里，
 * 这里只按方向铺 PanelGroup / Panel / PanelResizeHandle；拖分隔条的结果写回模型。
 */

import { Fragment } from 'react'
import { Panel, PanelGroup, PanelResizeHandle } from 'react-resizable-panels'
import type { LayoutNode } from '@/layout/regionModel'
import { useRegionStore } from '@/layout/regionStore'
import { PaneView } from './PaneView'

/** 区的 key 与 split 的 key 各取各的 id（都为稳定值，重排时不会误重建） */
function keyOf(node: LayoutNode): string {
  return node.type === 'pane' ? node.pane.id : node.id
}

export function RegionTree() {
  const layout = useRegionStore((s) => s.layout)
  return <NodeView node={layout} />
}

function NodeView({ node }: { node: LayoutNode }) {
  const resize = useRegionStore((s) => s.resize)

  if (node.type === 'pane') return <PaneView pane={node.pane} />

  const horizontal = node.direction === 'row'
  return (
    <PanelGroup
      direction={horizontal ? 'horizontal' : 'vertical'}
      id={node.id}
      className="h-full min-h-0 min-w-0"
      onLayout={(sizes) => resize(node.id, sizes)}
    >
      {node.children.map((child, index) => (
        <Fragment key={keyOf(child)}>
          {index > 0 && (
            <PanelResizeHandle
              className={
                horizontal
                  ? 'w-1 shrink-0 bg-border/60 hover:bg-primary/40 data-[resize-handle-state=drag]:bg-primary/60'
                  : 'h-1 shrink-0 bg-border/60 hover:bg-primary/40 data-[resize-handle-state=drag]:bg-primary/60'
              }
            />
          )}
          <Panel
            id={keyOf(child)}
            order={index}
            defaultSize={node.sizes[index] ?? 100 / node.children.length}
            minSize={10}
            className="min-h-0 min-w-0"
          >
            <NodeView node={child} />
          </Panel>
        </Fragment>
      ))}
    </PanelGroup>
  )
}