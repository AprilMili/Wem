/**
 * PaneView — 一个窗格：一组标签 + 激活标签的内容，也是拖标签的落点
 *
 * 拖标签（原生 HTML5 drag，application/x-wem-tab）到窗格上：离边缘 22% 内算往那个方向拆出新窗格，
 * 中间算并入这个窗格。拆不动（已 4 个窗格）、或拖的就是这个窗格唯一的标签（拆完源窗格就收起，
 * 等于没拆）时不给落点，dragover 不拦。落点用一层高亮画出来。
 * 拖标签：落到哪个窗格就追加到那个窗格末尾并激活；dragover 里必须 preventDefault，否则 drop 不触发。
 */

import { useState, type DragEvent, type MouseEvent } from 'react'
import { X } from 'lucide-react'
import { canSplit, paneOfTab, type PaneNode, type SplitDirection } from '@/layout/windowModel'
import type { LayoutTab } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { TabContent } from './TabContent'

/** 标签拖动的数据类型：只认自家标签 */
const TAB_DRAG_TYPE = 'application/x-wem-tab'
/** 离边缘这么多以内算「往这个方向拆」 */
const SPLIT_EDGE = 0.22

type DropTarget =
  | { kind: 'center' }
  | { kind: 'split'; direction: SplitDirection; placement: 'before' | 'after' }

export function PaneView({ pane }: { pane: PaneNode }) {
  const panes = useWindowStore((s) => s.panes)
  const draggingTabId = useWindowStore((s) => s.draggingTabId)
  const setDraggingTab = useWindowStore((s) => s.setDraggingTab)
  const focusPane = useWindowStore((s) => s.focusPane)
  const focusTab = useWindowStore((s) => s.focusTab)
  const closeTab = useWindowStore((s) => s.closeTab)
  const moveTab = useWindowStore((s) => s.moveTab)
  const splitPane = useWindowStore((s) => s.splitPane)
  /** 正拖到这个窗格上的落点：画高亮，drop 时按它执行 */
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)

  const tabs = pane.tabs.map((tabId) => panes.tabs[tabId]).filter((tab) => tab !== undefined)
  const activeTab = pane.activeTabId === null ? null : (panes.tabs[pane.activeTabId] ?? null)
  const isActivePane = panes.activePaneId === pane.id

  /** 落点判定：按鼠标在窗格里的位置算；不给落点的情况见文件头 */
  const targetFor = (event: DragEvent<HTMLElement>): DropTarget | null => {
    if (draggingTabId === null) return null
    const rect = event.currentTarget.getBoundingClientRect()
    const x = (event.clientX - rect.left) / rect.width
    const y = (event.clientY - rect.top) / rect.height
    const own = paneOfTab(panes, draggingTabId) === pane.id
    const side =
      x < SPLIT_EDGE ? 'left' : x > 1 - SPLIT_EDGE ? 'right' : y < SPLIT_EDGE ? 'top' : y > 1 - SPLIT_EDGE ? 'bottom' : null
    if (side === null) return own ? null : { kind: 'center' }
    if (!canSplit(panes) || (own && pane.tabs.length <= 1)) return null
    if (side === 'left') return { kind: 'split', direction: 'row', placement: 'before' }
    if (side === 'right') return { kind: 'split', direction: 'row', placement: 'after' }
    if (side === 'top') return { kind: 'split', direction: 'column', placement: 'before' }
    return { kind: 'split', direction: 'column', placement: 'after' }
  }

  const onDragOver = (event: DragEvent<HTMLElement>): void => {
    const target = targetFor(event)
    // 不 preventDefault，drop 根本不会触发（浏览器默认拒绝放置）
    if (target === null) {
      setDropTarget(null)
      return
    }
    event.preventDefault()
    event.dataTransfer.dropEffect = 'move'
    setDropTarget(target)
  }

  // dragleave 在指针移进子元素时也会触发：只有真的离开本窗格才收起高亮
  const onDragLeave = (event: DragEvent<HTMLElement>): void => {
    const next = event.relatedTarget
    if (!(next instanceof Node && event.currentTarget.contains(next))) setDropTarget(null)
  }

  const onDrop = (event: DragEvent<HTMLElement>): void => {
    const target = targetFor(event)
    setDropTarget(null)
    if (target === null || draggingTabId === null) return
    event.preventDefault()
    if (target.kind === 'center') moveTab(draggingTabId, pane.id)
    else splitPane(pane.id, target.direction, draggingTabId, target.placement)
    setDraggingTab(null)
  }

  /** 关标签：文件标签有没保存的改动时先问一句；关掉后它的编辑会话一并忘掉 */
  const requestClose = (tab: LayoutTab): void => {
    if (tab.filePath !== undefined && isDirty(useFileEditorStore.getState().sessions[tab.filePath])) {
      if (!window.confirm(`「${tab.title}」有未保存的改动，确定关闭？`)) return
    }
    closeTab(tab.id)
    if (tab.filePath !== undefined) useFileEditorStore.getState().forget(tab.filePath)
  }

  const onMouseDown = (event: MouseEvent<HTMLElement>): void => {
    // 已经是焦点窗格就不必再写一次布局；点标签自己的按钮也不算「点进窗格」
    if (!isActivePane && !(event.target as HTMLElement).closest('button')) focusPane(pane.id)
  }

  return (
    <div
      onMouseDown={onMouseDown}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      className={`relative flex min-h-0 min-w-0 flex-1 flex-col bg-background ${isActivePane ? '' : 'text-muted-foreground'}`}
    >
      <div className="flex shrink-0 items-stretch gap-1 border-b border-border bg-muted/20 px-1 py-0.5">
        <div className="flex min-w-0 flex-1 gap-0.5 overflow-x-auto">
          {tabs.map((tab) => (
            <TabButton
              key={tab.id}
              tab={tab}
              active={tab.id === pane.activeTabId}
              onActivate={() => focusTab(tab.id)}
              onClose={() => requestClose(tab)}
              onDragStart={setDraggingTab}
              onDragEnd={() => setDraggingTab(null)}
            />
          ))}
        </div>
      </div>

      {activeTab !== null ? (
        <div className="min-h-0 flex-1 overflow-hidden">
          <TabContent tab={activeTab} active={isActivePane} />
        </div>
      ) : (
        <div className="flex flex-1 items-center justify-center p-3">
          <div className="w-full rounded-md border border-dashed border-border px-3 py-6 text-center text-[11px] text-muted-foreground">
            从侧边栏打开一个对话或文件
          </div>
        </div>
      )}

      {/* 落点高亮：中间是整块，边缘是对应那一侧的窄带 */}
      {dropTarget !== null && (
        <div
          className={`pointer-events-none absolute rounded-md bg-primary/10 ring-2 ring-inset ring-primary/50 ${
            dropTarget.kind === 'center'
              ? 'inset-1'
              : dropTarget.direction === 'row'
                ? `inset-y-1 ${dropTarget.placement === 'before' ? 'left-1' : 'right-1'} w-[45%]`
                : `inset-x-1 ${dropTarget.placement === 'before' ? 'top-1' : 'bottom-1'} h-[45%]`
          }`}
        />
      )}
    </div>
  )
}

function TabButton({
  tab,
  active,
  onActivate,
  onClose,
  onDragStart,
  onDragEnd,
}: {
  tab: LayoutTab
  active: boolean
  onActivate: () => void
  onClose: () => void
  onDragStart(tabId: string): void
  onDragEnd(): void
}) {
  const session = useFileEditorStore((s) => (tab.filePath === undefined ? undefined : s.sessions[tab.filePath]))
  const dirty = tab.kind === 'code' && isDirty(session)
  return (
    <div
      draggable
      onDragStart={(event) => {
        event.dataTransfer.setData(TAB_DRAG_TYPE, tab.id)
        event.dataTransfer.effectAllowed = 'move'
        onDragStart(tab.id)
      }}
      onDragEnd={onDragEnd}
      onClick={onActivate}
      title={`${tab.title}${dirty ? '（未保存）' : ''}（拖到别的窗格可以搬过去，拖到窗格边缘可以拆分）`}
      className={`group flex max-w-[220px] shrink-0 cursor-grab items-center gap-1 rounded px-1.5 py-0.5 text-[11px] active:cursor-grabbing ${
        active ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:bg-accent/40'
      }`}
    >
      {dirty && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-primary" />}
      <span className="truncate">
        {tab.title}
        {dirty && ' *'}
      </span>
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