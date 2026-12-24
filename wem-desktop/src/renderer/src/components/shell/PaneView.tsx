/**
 * PaneView — 一个窗格：一组标签 + 激活标签的内容，也是拖标签的落点
 *
 * 没有标签时不画标签栏：平时是一句「从侧边栏打开一个对话或文件」加「新建对话」按钮（手里没有标签可拖，
 * 别拿拖放当引导）；拖着标签过来时才整块变成拖放目标（虚线框 + 「松手放到这里」）。有标签时标签条 40px，
 * 与外壳同底、不描底边线；标签是 28px 的圆角药丸，激活态是背景底加 1px 细环与轻影（不是下划线）。
 * 标签太多不换行，横向滚（滚轮在标签栏上左右滚），激活的标签自动滚到可见，裁断的两端各一片 20px 渐隐；
 * 最右端常驻「全部标签」菜单；中键点标签关闭。
 *
 * 拖标签（原生 HTML5 drag，application/x-wem-tab）到窗格上，三块地方三种落点，先认标签栏再认边缘：
 *  - 在标签栏上：插到指针所在的那个标签前/后（按标签中点判），拖到右边的空白处就是追加到末尾——
 *    自己窗格里重排走的也是这条路；
 *  - 在内容区、离边缘 22% 内：往那个方向拆出新窗格，那半边画一块半透明高亮。拆不动（已 4 个窗格）、
 *    或拖的就是这个窗格唯一的标签（拆完源窗格就收起，等于没拆）时不给落点；
 *  - 在内容区中间：并入这个窗格，整个窗格描边（自己窗格没什么可并入的，不给落点）。
 * 不给落点的 dragover 不拦。
 * 拖着的那个标签半透明，让人知道松手会搬走的是它。dragover 里必须 preventDefault，否则 drop 不触发；
 * drop 里主动清掉 draggingTabId：源标签被搬走会卸载，它的 dragend 收不到。
 *
 * 根节点要 h-full：分屏后窗格是 react-resizable-panels 的 Panel（一个有确定高度的 flex 项，但不是 flex
 * 容器），不写 h-full 的话这里的高度只能靠内容撑，内容多了被 Panel 的 overflow 裁掉、少了留白。
 */

import {
  forwardRef,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent,
  type WheelEvent as ReactWheelEvent,
} from 'react'
import { MessageSquare, MousePointerClick, Plus, X } from 'lucide-react'
import { canSplit, isPaneNode, paneOfTab, type PaneNode, type SplitDirection } from '@/layout/windowModel'
import type { LayoutTab } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { newChatInCurrentFolder } from '@/lib/newChat'
import { isTerminalAvailable, openTerminalTab } from '@/components/terminal/openTerminalTab'
import { useFolderStore } from '@/stores/folderStore'
import { Button } from '@/components/ui/button'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { EmptyState } from '@/components/ui/empty-state'
import { revealFolderInFileTree } from '@/components/files/FileTree'
import { relativeSegments } from '@/lib/paths'
import { TabContent } from './TabContent'
import { TabNewMenu } from './TabNewMenu'
import { TabOverflowMenu } from './TabOverflowMenu'
import { TAB_ICONS, useTabState } from './tabMeta'
import { closeTabWithConfirm, closeTabsWithConfirm } from './closeTab'
import { TabContextMenuContent, TabStripContextMenuContent, type TabMenuHandlers } from './tabContextMenu'

/** 标签拖动的数据类型：只认自家标签 */
const TAB_DRAG_TYPE = 'application/x-wem-tab'
/** 离边缘这么多以内算「往这个方向拆」 */
const SPLIT_EDGE = 0.22

type DropTarget =
  | { kind: 'center' }
  | { kind: 'insert'; index: number }
  | { kind: 'split'; direction: SplitDirection; placement: 'before' | 'after' }

/** 两次落点是不是一回事：一样就不更新状态，dragover 每秒几十次不该把整窗格重画一遍 */
function sameDropTarget(previous: DropTarget | null, next: DropTarget | null): boolean {
  if (previous === next) return true
  if (previous === null || next === null) return false
  if (previous.kind !== next.kind) return false
  if (previous.kind === 'insert' && next.kind === 'insert') return previous.index === next.index
  if (previous.kind === 'split' && next.kind === 'split') {
    return previous.direction === next.direction && previous.placement === next.placement
  }
  return true
}

/** 把焦点放到某个标签上（重建之后的下一次绘制；标签可能刚换了窗格） */
function focusTabElement(tabId: string): void {
  requestAnimationFrame(() => {
    document.querySelector<HTMLElement>(`[data-tab-id="${CSS.escape(tabId)}"]`)?.focus()
  })
}

/**
 * 指针落在标签栏上时该插到第几个：逐个看其它标签的中点，第一个中点在指针右边的就是插入位；
 * 都在左边（含拖到右边的空白处）就是末尾。拖着的那个标签不参与数（moveTab 的 index 也是按去掉它之后的表算）
 */
function insertIndexAt(strip: HTMLElement, clientX: number, draggingTabId: string): number {
  const others = Array.from(strip.querySelectorAll<HTMLElement>('[role="tab"]')).filter(
    (element) => element.dataset.tabId !== draggingTabId,
  )
  for (let index = 0; index < others.length; index++) {
    const rect = others[index].getBoundingClientRect()
    if (clientX < rect.left + rect.width / 2) return index
  }
  return others.length
}

export function PaneView({ pane }: { pane: PaneNode }) {
  const panes = useWindowStore((s) => s.panes)
  const draggingTabId = useWindowStore((s) => s.draggingTabId)
  const setDraggingTab = useWindowStore((s) => s.setDraggingTab)
  const focusPane = useWindowStore((s) => s.focusPane)
  const focusTab = useWindowStore((s) => s.focusTab)
  const moveTab = useWindowStore((s) => s.moveTab)
  const splitPane = useWindowStore((s) => s.splitPane)
  /** 正拖到这个窗格上的落点：画高亮，drop 时按它执行 */
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)
  /** 标签条外框（role=tablist）与滚动容器：前者判拖放落点，后者滚激活标签 */
  const tabBar = useRef<HTMLDivElement>(null)
  const strip = useRef<HTMLDivElement>(null)
  const activeElement = useRef<HTMLDivElement>(null)
  /** 空窗格的「新建对话」按钮：关掉最后一个标签后焦点落到这里 */
  const emptyAction = useRef<HTMLButtonElement>(null)
  const [focusEmpty, setFocusEmpty] = useState(false)
  /** 标签区左右两端有没有被裁掉的内容：决定边缘渐隐显不显示 */
  const [scrollEdges, setScrollEdges] = useState({ left: false, right: false })

  const tabs = pane.tabs.map((tabId) => panes.tabs[tabId]).filter((tab) => tab !== undefined)
  const activeTab = pane.activeTabId === null ? null : (panes.tabs[pane.activeTabId] ?? null)
  const isActivePane = panes.activePaneId === pane.id
  const folder = useFolderStore((s) => s.dir)
  const terminalAvailable = isTerminalAvailable()
  const terminalDisabled = folder === null || !terminalAvailable
  const terminalDisabledHint = folder === null ? '先打开工作台' : '只在桌面端可用'

  const updateEdges = useCallback((): void => {
    const container = strip.current
    if (container === null) return
    const left = container.scrollLeft > 0
    const right = container.scrollLeft + container.clientWidth < container.scrollWidth - 1
    setScrollEdges((previous) => (previous.left === left && previous.right === right ? previous : { left, right }))
  }, [])

  useLayoutEffect(() => {
    const container = strip.current
    const element = activeElement.current
    if (container === null || element === null) return
    // 只滚标签栏自己，不动任何祖先（scrollIntoView 会顺手把窗格内容也滚了）
    const left = element.offsetLeft
    const right = left + element.offsetWidth
    // 激活标签滚进视野时左右各留 8px；直接赋值，不做平滑动画（避免开屏跳帧、不与 120ms 过渡叠加）
    const margin = 8
    if (left - margin < container.scrollLeft) container.scrollLeft = Math.max(0, left - margin)
    else if (right + margin > container.scrollLeft + container.clientWidth) {
      container.scrollLeft = right + margin - container.clientWidth
    }
    updateEdges()
  }, [pane.activeTabId, tabs.length, updateEdges])

  useLayoutEffect(() => {
    const container = strip.current
    if (container === null) return
    updateEdges()
    const observer = new ResizeObserver(updateEdges)
    observer.observe(container)
    return () => observer.disconnect()
  }, [updateEdges])

  // 关掉最后一个标签后把焦点交给空态主按钮（等空态挂上再聚焦）
  useEffect(() => {
    if (!focusEmpty || tabs.length > 0) return
    const frame = requestAnimationFrame(() => {
      emptyAction.current?.focus()
      setFocusEmpty(false)
    })
    return () => cancelAnimationFrame(frame)
  }, [focusEmpty, tabs.length])

  /** 滚轮在标签栏上左右滚：纵向的滚动量转成横向，标签再多也不用拖滚动条 */
  const onStripWheel = (event: ReactWheelEvent<HTMLDivElement>): void => {
    const viewport = strip.current
    if (viewport === null) return
    if (viewport.scrollWidth <= viewport.clientWidth) return
    if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) viewport.scrollLeft += event.deltaY
  }

  /** 落点判定：先认标签栏，再认边缘，最后才是中间；不给落点的情况见文件头 */
  const targetFor = (event: DragEvent<HTMLElement>): DropTarget | null => {
    if (draggingTabId === null) return null
    // 标签栏优先：它贴着窗格顶边，不先认就会被「顶边 22% 拆分」抢走
    const bar = tabBar.current
    if (bar !== null) {
      const barRect = bar.getBoundingClientRect()
      if (event.clientY >= barRect.top && event.clientY <= barRect.bottom) {
        return { kind: 'insert', index: insertIndexAt(bar, event.clientX, draggingTabId) }
      }
    }
    const rect = event.currentTarget.getBoundingClientRect()
    const x = (event.clientX - rect.left) / rect.width
    const y = (event.clientY - rect.top) / rect.height
    const own = paneOfTab(panes, draggingTabId) === pane.id
    const side =
      x < SPLIT_EDGE ? 'left' : x > 1 - SPLIT_EDGE ? 'right' : y < SPLIT_EDGE ? 'top' : y > 1 - SPLIT_EDGE ? 'bottom' : null
    if (side === null) {
      // 并入不减窗格数，满了 4 格也照常能并
      return own ? null : { kind: 'center' }
    }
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
      setDropTarget((previous) => (previous === null ? previous : null))
      return
    }
    event.preventDefault()
    event.dataTransfer.dropEffect = 'move'
    setDropTarget((previous) => (sameDropTarget(previous, target) ? previous : target))
  }

  // dragleave 在指针移进子元素时也会触发：只有真的离开本窗格才收起高亮
  const onDragLeave = (event: DragEvent<HTMLElement>): void => {
    const next = event.relatedTarget
    if (!(next instanceof Node && event.currentTarget.contains(next))) {
      setDropTarget((previous) => (previous === null ? previous : null))
    }
  }

  const onDrop = (event: DragEvent<HTMLElement>): void => {
    const target = targetFor(event)
    setDropTarget(null)
    if (target === null || draggingTabId === null) return
    event.preventDefault()
    if (target.kind === 'center') moveTab(draggingTabId, pane.id)
    else if (target.kind === 'insert') moveTab(draggingTabId, pane.id, target.index)
    else splitPane(pane.id, target.direction, draggingTabId, target.placement)
    // 搬走的标签随重渲染换了位置：焦点跟着它走，别掉回 body
    focusTabElement(draggingTabId)
    setDraggingTab(null)
  }

  /** 关标签：有未保存的代码改动先确认（closeTab）；关掉后焦点落到本窗格剩下的激活标签上 */
  const requestClose = (tab: LayoutTab): void => {
    closeTabWithConfirm(tab)
    const after = useWindowStore.getState().panes.nodes[pane.id]
    if (isPaneNode(after) && after.activeTabId !== null) focusTabElement(after.activeTabId)
    else if (isPaneNode(after) && after.tabs.length === 0) setFocusEmpty(true)
  }

  /** 标签栏键盘导航：←→ 换标签（Home / End 到两头）；标签自己认 Enter / 空格 */
  const onStripKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    const target = event.target as HTMLElement
    if (target.getAttribute('role') !== 'tab') return
    const current = tabs.findIndex((tab) => tab.id === target.dataset['tabId'])
    if (current < 0) return
    let next = -1
    if (event.key === 'ArrowRight') next = (current + 1) % tabs.length
    else if (event.key === 'ArrowLeft') next = (current - 1 + tabs.length) % tabs.length
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = tabs.length - 1
    if (next < 0) return
    event.preventDefault()
    const id = tabs[next]?.id
    if (id === undefined) return
    focusTab(id)
    focusTabElement(id)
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

  /** 空窗格上的「新建对话」：归当前的文件夹（规则在 lib/newChat），标签开在这个窗格里 */
  const openNewChat = (): void => {
    focusPane(pane.id)
    newChatInCurrentFolder()
  }

  /** 标签条「+」菜单的新建终端：在这个窗格里开；没有工作台时菜单项已禁用 */
  const openNewTerminal = (): void => {
    focusPane(pane.id)
    void openTerminalTab().catch((cause: unknown) => {
      console.warn('[terminal] 新建终端失败：', cause)
    })
  }

  /** 关完一批标签后焦点落到窗格剩下的激活标签；窗格空了交给空态主按钮 */
  const focusAfterClose = (): void => {
    const after = useWindowStore.getState().panes.nodes[pane.id]
    if (isPaneNode(after) && after.activeTabId !== null) focusTabElement(after.activeTabId)
    else if (isPaneNode(after) && after.tabs.length === 0) setFocusEmpty(true)
  }

  const closeMany = (subset: LayoutTab[]): void => {
    if (subset.length === 0) return
    if (!closeTabsWithConfirm(subset)) return
    focusAfterClose()
  }

  /** 标签右键菜单的四个关闭范围（只在这个窗格里） */
  const menuHandlers: TabMenuHandlers = {
    close: requestClose,
    closeOthers: (tab) => {
      // 留下来的那一条成为激活标签：关完其它之后焦点和视线都落在它上面
      useWindowStore.getState().focusTab(tab.id)
      closeMany(tabs.filter((candidate) => candidate.id !== tab.id))
    },
    closeRight: (tab) => {
      const index = tabs.findIndex((candidate) => candidate.id === tab.id)
      if (index >= 0) closeMany(tabs.slice(index + 1))
    },
    closeAll: () => closeMany(tabs),
    reveal: (tab) => {
      if (tab.filePath === undefined || folder === null) return
      // 和面包屑点文件夹同一条路：切到文件视图、在树里展开到它并滚到可见
      useWindowStore.getState().setSidebarView('files')
      revealFolderInFileTree(folder, tab.filePath)
    },
  }

  // 落点高亮：拆分是那半边一块半透明区（告诉你松手会在这儿长出新窗格），并入是整个窗格描边，
  // 插入是标签栏染色 + 插入位前一道竖线
  const overlayTarget = dropTarget !== null && dropTarget.kind !== 'insert' ? dropTarget : null
  const overlay =
    overlayTarget !== null ? (
      <div
        className={`pointer-events-none absolute rounded-md bg-primary/15 ring-1 ring-inset ring-primary/40 ${
          overlayTarget.kind === 'center'
            ? 'inset-1 ring-2 ring-primary/50'
            : overlayTarget.direction === 'row'
              ? `inset-y-1 ${overlayTarget.placement === 'before' ? 'left-1' : 'right-1'} w-[calc(50%-6px)]`
              : `inset-x-1 ${overlayTarget.placement === 'before' ? 'top-1' : 'bottom-1'} h-[calc(50%-6px)]`
        }`}
      />
    ) : null
  /** 插入位：第几个「其它标签」前画竖线；等于其它标签的个数就是追加到末尾，线画在最后一个后面 */
  const othersCount = tabs.filter((tab) => tab.id !== draggingTabId).length
  const insertAt = dropTarget !== null && dropTarget.kind === 'insert' ? dropTarget.index : null
  /** 每个标签在「其它标签」里排第几（拖着的那个不算）：插入位的高亮按这个对 */
  const positionAmongOthers = (tabId: string): number => tabs.filter((tab) => tab.id !== draggingTabId).findIndex((tab) => tab.id === tabId)

  if (tabs.length === 0) {
    const dragging = draggingTabId !== null
    return (
      <div
        data-pane-id={pane.id}
        onMouseDown={onMouseDown}
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        onDrop={onDrop}
        className="relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background"
      >
        {/* 空窗格没有标签栏。平时是「从哪儿打开东西」；拖着标签过来时才整块是拖放目标 */}
        <div
          className={`pointer-events-none absolute inset-2 flex items-center justify-center rounded-lg ${
            dragging ? 'border border-dashed border-primary/50 bg-primary/5' : ''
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
                  <Button ref={emptyAction} size="sm" onClick={openNewChat}>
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
      data-pane-id={pane.id}
      onMouseDown={onMouseDown}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      className={`relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background ${isActivePane ? '' : 'text-muted-foreground'}`}
    >
      {/* 标签条空白处也能右键：标签自己的菜单（内层触发器）会拦下事件，落不到这里 */}
      <ContextMenu>
        <ContextMenuTrigger
          render={
            <div
              ref={tabBar}
              role="tablist"
              aria-label="打开的标签"
              aria-orientation="horizontal"
              onWheel={onStripWheel}
              onKeyDown={onStripKeyDown}
              className={`flex h-10 shrink-0 items-center gap-2 px-2 transition-colors ${
                insertAt !== null ? 'bg-accent/60' : 'bg-surface'
              }`}
            />
          }
        >
          <div className="relative flex h-7 min-w-0 flex-1 items-center">
            <div
              ref={strip}
              onScroll={updateEdges}
              className="scrollbar-none flex h-7 min-w-0 flex-1 items-center gap-1 overflow-x-auto overflow-y-hidden"
            >
              {tabs.map((tab, index) => (
                <TabButton
                  key={tab.id}
                  ref={tab.id === pane.activeTabId ? activeElement : undefined}
                  tab={tab}
                  active={tab.id === pane.activeTabId}
                  activeFocused={isActivePane}
                  dragging={tab.id === draggingTabId}
                  insertBefore={insertAt !== null && insertAt === positionAmongOthers(tab.id)}
                  canCloseOthers={tabs.length > 1}
                  canCloseRight={index < tabs.length - 1}
                  canReveal={
                    folder !== null &&
                    tab.filePath !== undefined &&
                    relativeSegments(folder, tab.filePath) !== null
                  }
                  menu={menuHandlers}
                  onActivate={() => focusTab(tab.id)}
                  onClose={() => requestClose(tab)}
                  onMouseDown={(event) => onTabMouseDown(event, tab)}
                  onDragStart={setDraggingTab}
                  onDragEnd={() => setDraggingTab(null)}
                />
              ))}
              {/* 插入位在末尾：最后一个标签后面一道竖线。标签栏能横向滚，线跟着内容走，所以不绝对定位 */}
              {insertAt !== null && insertAt === othersCount && (
                <span
                  aria-hidden="true"
                  className="pointer-events-none h-5 w-0.5 shrink-0 self-center rounded-full bg-primary"
                />
              )}
            </div>
            {scrollEdges.left && (
              <div
                aria-hidden="true"
                className="pointer-events-none absolute inset-y-0 left-0 w-5 bg-linear-to-r from-surface to-transparent"
              />
            )}
            {scrollEdges.right && (
              <div
                aria-hidden="true"
                className="pointer-events-none absolute inset-y-0 right-0 w-5 bg-linear-to-l from-surface to-transparent"
              />
            )}
          </div>
          <TabOverflowMenu
            tabs={tabs}
            activeTabId={pane.activeTabId}
            onSelect={(tabId) => {
              focusTab(tabId)
              focusTabElement(tabId)
            }}
          />
          <TabNewMenu
            terminalDisabled={terminalDisabled}
            terminalDisabledHint={terminalDisabledHint}
            onNewChat={openNewChat}
            onNewTerminal={openNewTerminal}
          />
        </ContextMenuTrigger>
        <TabStripContextMenuContent
          onNewChat={openNewChat}
          onNewTerminal={openNewTerminal}
          terminalDisabled={terminalDisabled}
          terminalDisabledHint={terminalDisabledHint}
          onCloseAll={() => closeMany(tabs)}
        />
      </ContextMenu>

      {/* 内容区是纵向 flex：h-full 的面板（对话、代码）与 flex-1 的面板（编辑器的停靠层）都能填满，不靠内容撑高度 */}
      {activeTab !== null ? (
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
          {/* 一个标签一份界面身份：切标签就是换一份面板，输入草稿、滚动跟随、回调闭包都不串到别的会话 */}
          <TabContent key={activeTab.id} tab={activeTab} active={isActivePane} />
        </div>
      ) : null}

      {overlay}
    </div>
  )
}

// 焦点环走 ring（box-shadow）：同一元素上的 outline-none 在 Tailwind 4 会把 --tw-outline-style 置成 none，
// focus-visible:outline-2 画不出来（ui-audit 实测 outline-style: none）；button.tsx 的 ring 写法已验证生效
const TabButton = forwardRef<HTMLDivElement, {
  tab: LayoutTab
  active: boolean
  /** 标签所在窗格是不是焦点窗格：激活态在无焦点窗格里不用阴影与正文色 */
  activeFocused: boolean
  dragging: boolean
  /** 拖到这个标签前松手会插在这儿：左侧 -3px 一道 2×20 的竖线 */
  insertBefore: boolean
  /** 右键菜单：「关闭其它」有没有对象 */
  canCloseOthers: boolean
  /** 右键菜单：「关闭右侧」有没有对象 */
  canCloseRight: boolean
  /** 右键菜单：「在文件树中定位」画不画（文件标签且路径在当前工作台里） */
  canReveal: boolean
  menu: TabMenuHandlers
  onActivate: () => void
  onClose: () => void
  onMouseDown(event: MouseEvent<HTMLElement>): void
  onDragStart(tabId: string): void
  onDragEnd(): void
}>(function TabButton(
  {
    tab, active, activeFocused, dragging, insertBefore, canCloseOthers, canCloseRight, canReveal, menu,
    onActivate, onClose, onMouseDown, onDragStart, onDragEnd,
  },
  ref,
) {
  const { dirty, running } = useTabState(tab)
  const activeHit = active && activeFocused
  // 只画一个点：未保存优先；文字上两样都写
  const stateTitle = `${dirty ? '（未保存）' : ''}${running ? '（运行中）' : ''}`
  const stateAria = `${dirty ? '，未保存' : ''}${running ? '，运行中' : ''}`
  const Icon = TAB_ICONS[tab.kind]
  return (
    <ContextMenu>
      <ContextMenuTrigger
        ref={ref}
        render={
          <div
            draggable
            role="tab"
            data-tab-id={tab.id}
            aria-selected={active}
            aria-label={`${tab.title}${stateAria}`}
            tabIndex={active ? 0 : -1}
            onKeyDown={(event) => {
              // 关闭钮上的回车是它自己的（别被当成「激活标签」拦下来）
              if (event.target !== event.currentTarget) return
              if (event.key !== 'Enter' && event.key !== ' ') return
              event.preventDefault()
              onActivate()
            }}
            onDragStart={(event) => {
              event.dataTransfer.setData(TAB_DRAG_TYPE, tab.id)
              event.dataTransfer.effectAllowed = 'move'
              onDragStart(tab.id)
            }}
            onDragEnd={onDragEnd}
            onClick={onActivate}
            onMouseDown={onMouseDown}
            title={`${tab.title}${stateTitle}（拖到别的窗格可以搬过去，拖到窗格边缘可以拆分）`}
            className={`group relative flex h-7 min-w-24 max-w-52 shrink-0 cursor-grab select-none items-center gap-1 rounded-md pl-2 pr-1 text-sm outline-none transition active:cursor-grabbing focus-visible:ring-2 focus-visible:ring-ring ${
              dragging ? 'opacity-40' : ''
            } ${
              active
                ? `bg-background font-semibold ring-1 ring-inset ring-border-subtle ${
                    activeFocused ? 'text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'
                  }`
                : 'font-medium text-muted-foreground hover:bg-accent hover:text-foreground'
            }`}
          />
        }
      >
        {insertBefore && (
          <span
            aria-hidden="true"
            className="pointer-events-none absolute top-1 bottom-1 w-0.5 rounded-full bg-primary"
            style={{ left: '-3px' }}
          />
        )}
        <Icon className="size-4 shrink-0" />
        {(dirty || running) && (
          <span
            aria-hidden="true"
            className={`size-1.5 shrink-0 rounded-full ${dirty ? 'bg-warning' : 'bg-primary'}`}
          />
        )}
        <span className="min-w-0 truncate text-left">{tab.title}</span>
        <Button
          variant="ghost"
          size="icon-xs"
          tabIndex={active ? 0 : -1}
          aria-label={`关闭：${tab.title}`}
          title="关闭标签"
          onClick={(event) => {
            event.stopPropagation()
            onClose()
          }}
          onMouseDown={(event) => event.stopPropagation()}
          className={`size-5 shrink-0 rounded-sm p-0 text-muted-foreground outline-none transition hover:bg-foreground/10 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring ${
            activeHit
              ? 'pointer-events-auto opacity-100'
              : 'pointer-events-none opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100'
          }`}
        >
          <X className="size-3" aria-hidden="true" />
        </Button>
      </ContextMenuTrigger>
      <TabContextMenuContent
        tab={tab}
        canCloseOthers={canCloseOthers}
        canCloseRight={canCloseRight}
        canReveal={canReveal}
        handlers={menu}
      />
    </ContextMenu>
  )
})
