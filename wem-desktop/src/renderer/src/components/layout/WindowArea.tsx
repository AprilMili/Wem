/**
 * WindowArea — 窗口区：递归画那棵分割树（窗格模型在 windowModel）
 *
 * 分割节点交给 react-resizable-panels：横排还是竖排、每份的比例都来自模型，拖分隔条改比例
 * 走 resizeSplit 写回模型。结构一变（拆、合、换上下文）就按新的孩子列表重新挂载，
 * 让每份的初始比例取自模型，而不是沿用旧的。
 */

import { Fragment } from 'react'
import { Panel, PanelGroup, PanelResizeHandle } from 'react-resizable-panels'
import { contextKeyOf } from '@/layout/contextModel'
import { useContextStore } from '@/layout/contextStore'
import {
  PANE_MIN_SIZE,
  isPaneNode,
  type PaneId,
  type SplitNode,
} from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { PaneView } from './PaneView'

export function WindowArea() {
  const rootId = useWindowStore((s) => s.panes.rootId)
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
      <NodeView id={rootId} />
    </div>
  )
}

function NodeView({ id }: { id: PaneId }) {
  const node = useWindowStore((s) => s.panes.nodes[id])
  if (node === undefined) return null
  return isPaneNode(node) ? <PaneView pane={node} /> : <SplitView node={node} />
}

function SplitView({ node }: { node: SplitNode }) {
  const resizeSplit = useWindowStore((s) => s.resizeSplit)
  const contextKey = contextKeyOf(useContextStore((s) => s.current))
  return (
    <PanelGroup
      // 结构或上下文一变就重新挂载，各份的初始比例从模型来
      key={`${contextKey}:${node.id}:${node.children.join('|')}`}
      direction={node.direction === 'row' ? 'horizontal' : 'vertical'}
      className="min-h-0 min-w-0 flex-1"
      onLayout={(sizes) => resizeSplit(node.id, sizes.map((size) => size / 100))}
    >
      {node.children.map((childId, index) => (
        <Fragment key={childId}>
          {index > 0 && (
            <PanelResizeHandle
              className={`bg-border-subtle transition-colors hover:bg-primary/50 data-[resize-handle-state=drag]:bg-primary/60 ${
                node.direction === 'row' ? 'w-px' : 'h-px'
              }`}
            />
          )}
          <Panel
            id={childId}
            order={index}
            minSize={PANE_MIN_SIZE * 100}
            defaultSize={(node.sizes[index] ?? 1 / node.children.length) * 100}
            className="min-h-0 min-w-0"
          >
            <NodeView id={childId} />
          </Panel>
        </Fragment>
      ))}
    </PanelGroup>
  )
}
