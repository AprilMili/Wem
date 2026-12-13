/**
 * PaneView — 一个区：标签条 + 内容
 *
 * 拖标签：拖到区中间＝合并进来，拖到四条边＝在那个方向切一刀（新区在落点那一侧）。
 * 落点用一个 zone 判定，界面上给出可见的插入条（边缘）或描边（区内），
 * `dragover` 里必须 preventDefault，否则 drop 不触发。
 *
 * 拖走最后一个标签，区会塌缩——那是模型的事（regionModel.closeTab/moveTab），
 * 这里只管转事件。
 */

import { useState } from 'react'
import { X } from 'lucide-react'
import type { LayoutTab, Pane } from '@/layout/regionModel'
import { useRegionStore } from '@/layout/regionStore'
import { TabContent } from './TabContent'

/** 标签拖动的数据类型：只认自家标签 */
export const TAB_DRAG_TYPE = 'application/x-wem-tab'
/** 距边这么近算「拆分」：边缘带（相对尺寸），中间是合并区 */
const EDGE_RATIO = 0.22

type DropZone = 'center' | 'left' | 'right' | 'top' | 'bottom'

/** 落点判定：先看是否贴边，都不贴就是合并到本区 */
function dropZone(relativeX: number, relativeY: number): DropZone {
  if (relativeX < EDGE_RATIO) return 'left'
  if (relativeX > 1 - EDGE_RATIO) return 'right'
  if (relativeY < EDGE_RATIO) return 'top'
  if (relativeY > 1 - EDGE_RATIO) return 'bottom'
  return 'center'
}

const INDICATOR: Record<Exclude<DropZone, 'center'>, string> = {
  left: 'inset-y-0 left-0 w-1',
  right: 'inset-y-0 right-0 w-1',
  top: 'inset-x-0 top-0 h-1',
  bottom: 'inset-x-0 bottom-0 h-1',
}

export function PaneView({ pane }: { pane: Pane }) {
  const focusTab = useRegionStore((s) => s.focusTab)
  const closeTab = useRegionStore((s) => s.closeTab)
  const moveTab = useRegionStore((s) => s.moveTab)
  const splitPaneAt = useRegionStore((s) => s.splitPaneAt)
  const [zone, setZone] = useState<DropZone | null>(null)

  const onDragOver = (event: React.DragEvent<HTMLDivElement>): void => {
    // 不 preventDefault，drop 根本不会触发（浏览器默认拒绝放置）
    event.preventDefault()
    event.dataTransfer.dropEffect = 'move'
    const rect = event.currentTarget.getBoundingClientRect()
    setZone(dropZone((event.clientX - rect.left) / rect.width, (event.clientY - rect.top) / rect.height))
  }

  const onDrop = (event: React.DragEvent<HTMLDivElement>): void => {
    event.preventDefault()
    const tabId = event.dataTransfer.getData(TAB_DRAG_TYPE)
    const where = zone
    setZone(null)
    if (tabId === '' || where === null) return
    if (where === 'center') {
      moveTab(tabId, pane.id)
      return
    }
    const direction = where === 'left' || where === 'right' ? 'row' : 'column'
    splitPaneAt(pane.id, direction, tabId, where === 'left' || where === 'top' ? 'before' : 'after')
  }

  const active = pane.tabs.find((tab) => tab.id === pane.activeTabId) ?? null

  return (
    <div
      onDragOver={onDragOver}
      onDragLeave={() => setZone(null)}
      onDrop={onDrop}
      className={`relative flex h-full min-h-0 min-w-0 flex-col bg-background ${
        zone === 'center' ? 'ring-2 ring-inset ring-primary/50' : ''
      }`}
    >
      <div className="flex shrink-0 items-stretch gap-0.5 overflow-x-auto border-b border-border bg-muted/20 px-1 py-0.5">
        {pane.tabs.map((tab) => (
          <TabButton
            key={tab.id}
            tab={tab}
            active={tab.id === pane.activeTabId}
            onActivate={() => focusTab(pane.id, tab.id)}
            onClose={() => closeTab(tab.id)}
          />
        ))}
        {pane.tabs.length === 0 && (
          <span className="px-1 py-0.5 text-[11px] text-muted-foreground">空区</span>
        )}
      </div>

      {active !== null ? (
        <div className="min-h-0 flex-1 overflow-hidden">
          <TabContent tab={active} active />
        </div>
      ) : (
        <div className="flex flex-1 items-center justify-center p-3">
          <div className="w-full rounded-md border border-dashed border-border px-3 py-6 text-center text-[11px] text-muted-foreground">
            拖一个标签到这里
          </div>
        </div>
      )}

      {zone !== null && zone !== 'center' && (
        <div className={`pointer-events-none absolute bg-primary/60 ${INDICATOR[zone]}`} />
      )}
    </div>
  )
}

function TabButton({
  tab,
  active,
  onActivate,
  onClose,
}: {
  tab: LayoutTab
  active: boolean
  onActivate: () => void
  onClose: () => void
}) {
  return (
    <div
      draggable
      onDragStart={(event) => {
        event.dataTransfer.setData(TAB_DRAG_TYPE, tab.id)
        event.dataTransfer.effectAllowed = 'move'
      }}
      onClick={onActivate}
      title={`${tab.title}（拖到别处可以搬家或拆区）`}
      className={`group flex max-w-[220px] shrink-0 cursor-grab items-center gap-1 rounded px-1.5 py-0.5 text-[11px] active:cursor-grabbing ${
        active ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:bg-accent/40'
      }`}
    >
      <span className="truncate">{tab.title}</span>
      <button
        onClick={(event) => {
          event.stopPropagation()
          onClose()
        }}
        title="关闭标签"
        className="shrink-0 rounded p-0.5 text-muted-foreground opacity-0 hover:bg-accent hover:text-foreground group-hover:opacity-100 cursor-pointer"
      >
        <X className="h-2.5 w-2.5" />
      </button>
    </div>
  )
}