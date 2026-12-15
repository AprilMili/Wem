/**
 * 窗口区与侧边栏的 store
 *
 * 形状与规则都在 windowModel.ts（纯函数）；这里做三件事：把变更套到**当前上下文**的那份上、
 * 把整份文档写回主进程的本地配置（重启要原样恢复，所以不放 localStorage）、跟着上下文切换
 * 换掉界面看到的那份（contextStore 一变，这里就换成新上下文自己的窗口区与右侧边栏状态）。
 * 左侧边栏与两条活动栏的宽度是全局的，不跟上下文走。
 */

import { create } from 'zustand'
import { wemBridge } from '@/api/wemBridge'
import { contextKeyOf } from './contextModel'
import { useContextStore } from './contextStore'
import {
  type Layout,
  type LayoutTab,
  type PaneId,
  type PaneLayout,
  type RightSidebarView,
  type RightSidebarState,
  type SidebarView,
  type SplitDirection,
  closeTab as closeTabIn,
  closeTabsOutside as closeTabsOutsideIn,
  contextLayoutOf,
  defaultLayout,
  defaultPaneLayout,
  defaultRightSidebar,
  deserializeLayout,
  focusPane as focusPaneIn,
  focusTab as focusTabIn,
  moveTab as moveTabIn,
  openTab as openTabIn,
  retitleTab as retitleTabIn,
  serializeLayout,
  setActivityWidth as setActivityWidthIn,
  setRightActivityWidth as setRightActivityWidthIn,
  setRightSidebarView as setRightSidebarViewIn,
  setRightSidebarWidth as setRightSidebarWidthIn,
  setSidebarView as setSidebarViewIn,
  setSidebarWidth as setSidebarWidthIn,
  resizeSplit as resizeSplitIn,
  splitPane as splitPaneIn,
  toggleRightSidebar as toggleRightSidebarIn,
  toggleSidebar as toggleSidebarIn,
  withPaneLayout,
} from './windowModel'

interface WindowStore {
  /** 整份持久化文档：所有上下文的那份 + 左右活动栏与侧边栏的宽度、左侧边栏 */
  doc: Layout
  /** 当前上下文的窗口区：界面只读它 */
  panes: PaneLayout
  /** 当前上下文右侧边栏的开合与选中 */
  right: RightSidebarState
  /** 是否已从主进程读过一次（读之前先用默认值顶着画；换文件夹关标签要等它读完） */
  hydrated: boolean
  /** 正拖着的标签 id：各窗格各画各的，靠它算落点。不持久化 */
  draggingTabId: string | null
  hydrate(): Promise<void>
  /** 开标签：已经在某个窗格里就切过去，否则开到焦点窗格 */
  openTab(tab: LayoutTab): void
  closeTab(tabId: string): void
  /** 换文件夹（或知识库）后，把不属于它的 code / note 标签关掉；规则在 windowModel */
  closeTabsOutside(folder: string | null, workspace: string | null): void
  /** 把标签挪到某个窗格（index 默认末尾）并激活；源窗格空了收起 */
  moveTab(tabId: string, toPaneId: PaneId, index?: number): void
  /** 把窗格拆成两个，标签搬进新窗格 */
  splitPane(paneId: PaneId, direction: SplitDirection, tabId: string, placement: 'before' | 'after'): void
  resizeSplit(splitId: string, sizes: number[]): void
  focusTab(tabId: string): void
  focusPane(paneId: PaneId): void
  setDraggingTab(tabId: string | null): void
  retitle(tabId: string, title: string): void
  setSidebarView(view: SidebarView): void
  toggleSidebar(): void
  setSidebarWidth(width: number): void
  setActivityWidth(width: number): void
  setRightSidebarView(view: RightSidebarView): void
  toggleRightSidebar(): void
  setRightSidebarWidth(width: number): void
  setRightActivityWidth(width: number): void
}

/** 写盘去抖：拖分隔条会连发几十次变更，攒 300ms 再落一次 */
const SAVE_DEBOUNCE_MS = 300
let saveTimer: ReturnType<typeof setTimeout> | null = null

export const useWindowStore = create<WindowStore>()((set, get) => {
  const currentKey = (): string => contextKeyOf(useContextStore.getState().current)

  /** 要落盘的那一份：整份文档，每次都从 store 取最新值，不各拼一份 */
  const scheduleSave = (): void => {
    const bridge = wemBridge()
    if (bridge === null) return
    if (saveTimer !== null) clearTimeout(saveTimer)
    saveTimer = setTimeout(() => {
      saveTimer = null
      bridge.layout.write(serializeLayout(get().doc)).catch((error: unknown) => {
        console.warn('[layout] 布局保存失败：', error)
      })
    }, SAVE_DEBOUNCE_MS)
  }

  /** 文档级变更的唯一出口：整份换掉，界面读的那两份（窗口区、右侧边栏）顺手对一遍 */
  const commitDoc = (doc: Layout): void => {
    const current = contextLayoutOf(doc, currentKey())
    set({ doc, panes: current.pane, right: current.right })
    scheduleSave()
  }
  /** 只换当前上下文的窗口区 */
  const commitPanes = (panes: PaneLayout): void => commitDoc(withPaneLayout(get().doc, currentKey(), panes))

  // 上下文一换，界面看到的窗口区与右侧边栏整体换成新上下文自己那份
  useContextStore.subscribe((state, previous) => {
    if (state.current === previous.current) return
    const current = contextLayoutOf(get().doc, contextKeyOf(state.current))
    set({ panes: current.pane, right: current.right })
  })

  return {
    doc: defaultLayout(),
    panes: defaultPaneLayout(),
    right: defaultRightSidebar(),
    hydrated: false,
    draggingTabId: null,

    async hydrate() {
      const bridge = wemBridge()
      if (bridge === null) {
        set({ hydrated: true })
        return
      }
      try {
        // 旧形态（分割树、left/right、main/secondary、没有 contexts 的）与坏数据在 deserializeLayout 里整份回默认
        const doc = deserializeLayout(await bridge.layout.read())
        const current = contextLayoutOf(doc, currentKey())
        set({ doc, panes: current.pane, right: current.right, hydrated: true })
      } catch (error) {
        console.warn('[layout] 布局读取失败，改用默认值：', error)
        set({ hydrated: true })
      }
    },

    openTab: (tab) => commitPanes(openTabIn(get().panes, tab)),
    closeTab: (tabId) => commitPanes(closeTabIn(get().panes, tabId)),
    closeTabsOutside: (folder, workspace) => commitPanes(closeTabsOutsideIn(get().panes, folder, workspace)),
    moveTab: (tabId, toPaneId, index) => commitPanes(moveTabIn(get().panes, tabId, toPaneId, index)),
    splitPane: (paneId, direction, tabId, placement) =>
      commitPanes(splitPaneIn(get().panes, paneId, direction, tabId, placement)),
    resizeSplit: (splitId, sizes) => commitPanes(resizeSplitIn(get().panes, splitId, sizes)),
    focusTab: (tabId) => commitPanes(focusTabIn(get().panes, tabId)),
    focusPane: (paneId) => commitPanes(focusPaneIn(get().panes, paneId)),
    setDraggingTab: (tabId) => set({ draggingTabId: tabId }),
    retitle: (tabId, title) => commitPanes(retitleTabIn(get().panes, tabId, title)),
    setSidebarView: (view) => commitDoc(setSidebarViewIn(get().doc, view)),
    toggleSidebar: () => commitDoc(toggleSidebarIn(get().doc)),
    setSidebarWidth: (width) => commitDoc(setSidebarWidthIn(get().doc, width)),
    setActivityWidth: (width) => commitDoc(setActivityWidthIn(get().doc, width)),
    setRightSidebarView: (view) => commitDoc(setRightSidebarViewIn(get().doc, currentKey(), view)),
    toggleRightSidebar: () => commitDoc(toggleRightSidebarIn(get().doc, currentKey())),
    setRightSidebarWidth: (width) => commitDoc(setRightSidebarWidthIn(get().doc, width)),
    setRightActivityWidth: (width) => commitDoc(setRightActivityWidthIn(get().doc, width)),
  }
})
