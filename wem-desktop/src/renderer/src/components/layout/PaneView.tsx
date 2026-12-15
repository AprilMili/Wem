/**
 * PaneView — 一个窗格：一组标签 + 激活标签的内容，也是拖标签的落点
 *
 * 没有标签时不画标签栏：平时是一句「从侧边栏打开一个对话或文件」加「新建对话」按钮（手里没有标签可拖，
 * 别拿拖放当引导）；拖着标签过来时才整块变成拖放目标（虚线框 + 「松手放到这里」）。有标签时标签栏 34px，
 * 底下一条 1px 分隔线。标签太多不换行，横向滚（滚轮在标签栏上左右滚），激活的标签自动滚到可见；
 * 中键点标签关闭。
 *
 * 拖标签（原生 HTML5 drag，application/x-wem-tab）到窗格上：离边缘 22% 内算往那个方向拆出新窗格，
 * 那半边画一块半透明高亮；中间算并入这个窗格，整个窗格描边。拆不动（已 4 个窗格）、或拖的就是
 * 这个窗格唯一的标签（拆完源窗格就收起，等于没拆）时不给落点，dragover 不拦。
 * 拖着的那个标签半透明，让人知道松手会搬走的是它。
 * dragover 里必须 preventDefault，否则 drop 不触发。
 */

import { forwardRef, useEffect, useRef, useState, type DragEvent, type MouseEvent, type WheelEvent as ReactWheelEvent } from 'react'
import { FileCode, FileText, MessageSquare, MousePointerClick, Plus, Sparkles, X } from 'lucide-react'
import { canSplit, CHAT_TAB, paneOfTab, type PaneNode, type SplitDirection, type TabKind } from '@/layout/windowModel'
import type { LayoutTab } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { useAgentStore } from '@/stores/agentStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { TabContent } from './TabContent'

/** 标签拖动的数据类型：只认自家标签 */
const TAB_DRAG_TYPE = 'application/x-wem-tab'
/** 离边缘这么多以内算「往这个方向拆」 */
const SPLIT_EDGE = 0.22

type DropTarget =
  | { kind: 'center' }
  | { kind: 'split'; direction: SplitDirection; placement: 'before' | 'after' }

/** 标签种类 → 图标：标签上 14px，一眼分清是会话、笔记还是代码 */
const TAB_ICONS: Record<TabKind, typeof FileText> = {
  chat: MessageSquare,
  assistant: Sparkles,
  note: FileText,
  code: FileCode,
}

export function PaneView({ pane }: { pane: PaneNode }) {
  const panes = useWindowStore((s) => s.panes)
  const draggingTabId = useWindowStore((s) => s.draggingTabId)
  const setDraggingTab = useWindowStore((s) => s.setDraggingTab)
  const focusPane = useWindowStore((s) => s.focusPane)
  const focusTab = useWindowStore((s) => s.focusTab)
  const closeTab = useWindowStore((s) => s.closeTab)
  const moveTab = useWindowStore((s) => s.moveTab)
  const splitPane = useWindowStore((s) => s.splitPane)
  const openTab = useWindowStore((s) => s.openTab)
  /** 正拖到这个窗格上的落点：画高亮，drop 时按它执行 */
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)
  /** 标签栏的滚动容器与激活标签：切换标签后把激活的滚到可见 */
  const strip = useRef<HTMLDivElement>(null)
  const activeElement = useRef<HTMLDivElement>(null)

  const tabs = pane.tabs.map((tabId) => panes.tabs[tabId]).filter((tab) => tab !== undefined)
  const activeTab = pane.activeTabId === null ? null : (panes.tabs[pane.activeTabId] ?? null)
  const isActivePane = panes.activePaneId === pane.id

  useEffect(() => {
    const container = strip.current
    const element = activeElement.current
    if (container === null || element === null) return
    // 只滚标签栏自己，不动任何祖先（scrollIntoView 会顺手把窗格内容也滚了）
    const left = element.offsetLeft
    const right = left + element.offsetWidth
    if (left < container.scrollLeft) container.scrollLeft = left
    else if (right > container.scrollLeft + container.clientWidth) {
      container.scrollLeft = right - container.clientWidth
    }
  }, [pane.activeTabId, tabs.length])

  /** 滚轮在标签栏上左右滚：纵向的滚动量转成横向，标签再多也不用拖滚动条 */
  const onStripWheel = (event: ReactWheelEvent<HTMLDivElement>): void => {
    const container = event.currentTarget
    if (container.scrollWidth <= container.clientWidth) return
    if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) container.scrollLeft += event.deltaY
  }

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

  /** 中键点标签 = 关闭（VSCode 的习惯）；按下就拦掉，别触发浏览器的自动滚动 */
  const onTabMouseDown = (event: MouseEvent<HTMLElement>, tab: LayoutTab): void => {
    if (event.button !== 1) return
    event.preventDefault()
    requestClose(tab)
  }

  /** 空窗格上的「新建对话」：会话归当前文件夹，标签开在这个窗格里 */
  const openNewChat = (): void => {
    focusPane(pane.id)
    void useAgentStore.getState().ensureFolder()
    openTab(CHAT_TAB)
  }

  // 落点高亮：拆分是那半边一块半透明区（告诉你松手会在这儿长出新窗格），并入是整个窗格描边
  const overlay =
    dropTarget !== null ? (
      <div
        className={`pointer-events-none absolute rounded-md bg-primary/15 ring-1 ring-inset ring-primary/40 ${
          dropTarget.kind === 'center'
            ? 'inset-1 ring-2 ring-primary/50'
            : dropTarget.direction === 'row'
              ? `inset-y-1 ${dropTarget.placement === 'before' ? 'left-1' : 'right-1'} w-[calc(50%-6px)]`
              : `inset-x-1 ${dropTarget.placement === 'before' ? 'top-1' : 'bottom-1'} h-[calc(50%-6px)]`
        }`}
      />
    ) : null

  if (tabs.length === 0) {
    const dragging = draggingTabId !== null
    return (
      <div
        onMouseDown={onMouseDown}
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        onDrop={onDrop}
        className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-surface-1"
      >
        {/* 空窗格没有标签栏。平时是「从哪儿打开东西」；拖着标签过来时才整块是拖放目标 */}
        <div
          className={`pointer-events-none absolute inset-2 flex items-center justify-center rounded-lg ${
            dragging ? 'border border-dashed border-primary/50 bg-primary/5' : 'border border-dashed border-border-subtle'
          }`}
        >
          {dragging ? (
            <EmptyState icon={MousePointerClick} title="松手放到这里" hint="放到边缘可以拆出一个新窗格。" />
          ) : (
            <div className="pointer-events-auto">
              <EmptyState
                icon={MessageSquare}
                title="从侧边栏打开一个对话或文件"
                action={
                  <Button size="sm" onClick={openNewChat}>
                    <Plus /> 新建对话
                  </Button>
                }
              />
            </div>
          )}
        </div>
        {overlay}
      </div>
    )
  }

  return (
    <div
      onMouseDown={onMouseDown}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      className={`relative flex min-h-0 min-w-0 flex-1 flex-col bg-surface-1 ${isActivePane ? '' : 'text-muted-foreground'}`}
    >
      <div
        ref={strip}
        onWheel={onStripWheel}
        className="flex h-[34px] shrink-0 items-end gap-1 overflow-x-auto border-b border-border-subtle bg-surface-2 px-1 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
      >
        {tabs.map((tab) => (
          <TabButton
            key={tab.id}
            ref={tab.id === pane.activeTabId ? activeElement : undefined}
            tab={tab}
            active={tab.id === pane.activeTabId}
            dragging={tab.id === draggingTabId}
            onActivate={() => focusTab(tab.id)}
            onClose={() => requestClose(tab)}
            onMouseDown={(event) => onTabMouseDown(event, tab)}
            onDragStart={setDraggingTab}
            onDragEnd={() => setDraggingTab(null)}
          />
        ))}
      </div>

      {activeTab !== null ? (
        <div className="min-h-0 flex-1 overflow-hidden">
          <TabContent tab={activeTab} active={isActivePane} />
        </div>
      ) : null}

      {overlay}
    </div>
  )
}

const TabButton = forwardRef<HTMLDivElement, {
  tab: LayoutTab
  active: boolean
  dragging: boolean
  onActivate: () => void
  onClose: () => void
  onMouseDown(event: MouseEvent<HTMLElement>): void
  onDragStart(tabId: string): void
  onDragEnd(): void
}>(function TabButton(
  { tab, active, dragging, onActivate, onClose, onMouseDown, onDragStart, onDragEnd },
  ref,
) {
  const session = useFileEditorStore((s) => (tab.filePath === undefined ? undefined : s.sessions[tab.filePath]))
  const dirty = tab.kind === 'code' && isDirty(session)
  const Icon = TAB_ICONS[tab.kind]
  return (
    <div
      ref={ref}
      draggable
      role="tab"
      aria-selected={active}
      onDragStart={(event) => {
        event.dataTransfer.setData(TAB_DRAG_TYPE, tab.id)
        event.dataTransfer.effectAllowed = 'move'
        onDragStart(tab.id)
      }}
      onDragEnd={onDragEnd}
      onClick={onActivate}
      onMouseDown={onMouseDown}
      title={`${tab.title}${dirty ? '（未保存）' : ''}（拖到别的窗格可以搬过去，拖到窗格边缘可以拆分）`}
      className={`group relative flex h-[34px] max-w-[220px] shrink-0 cursor-grab items-center gap-2 rounded-t-sm px-[10px] text-xs transition-colors ease-out active:cursor-grabbing ${
        dragging ? 'opacity-50' : ''
      } ${
        active
          ? 'bg-surface-1 text-foreground'
          : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
      }`}
    >
      <Icon className="h-3.5 w-3.5 shrink-0 opacity-70" />
      {dirty && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-primary" />}
      <span className="truncate">
        {tab.title}
        {dirty && ' *'}
      </span>
      {/* 激活态：底部 2px 主色下划线 */}
      {active && <span className="absolute inset-x-0 bottom-0 h-0.5 bg-primary" />}
      <button
        onClick={(event) => {
          event.stopPropagation()
          onClose()
        }}
        onMouseDown={(event) => event.stopPropagation()}
        title="关闭标签"
        className={`-mr-1 shrink-0 rounded-sm p-1 text-muted-foreground transition-opacity hover:bg-foreground/10 hover:text-foreground cursor-pointer ${
          active ? 'opacity-100' : 'opacity-0 group-hover:opacity-100'
        }`}
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  )
})
