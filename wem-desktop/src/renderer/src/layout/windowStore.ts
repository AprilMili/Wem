/**
 * 窗口区与侧边栏的 store
 *
 * 形状与规则都在 windowModel.ts（纯函数）；这里做两件事：把变更套到文档上、把整份文档写回主进程的
 * 本地配置（重启要原样恢复，所以不放 localStorage）。界面读 panes（窗口区）与 right（右侧边栏），
 * 两者都是文档上那一份的直接投影。
 */

import { create } from 'zustand'
import { wemBridge } from '@/api/wemBridge'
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
  bindTab as bindTabIn,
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
  /** 整份持久化文档：窗口区 + 右侧边栏 + 左右活动栏与侧边栏的宽度、左侧边栏 */
  doc: Layout
  /** 窗口区：界面只读它 */
  panes: PaneLayout
  /** 右侧边栏的开合与选中 */
  right: RightSidebarState
  /** 是否已从主进程读过一次（读之前先用默认值顶着画） */
  hydrated: boolean
  /** 正拖着的标签 id：各窗格各画各的，靠它算落点。不持久化 */
  draggingTabId: string | null
  hydrate(): Promise<void>
  /** 开标签：已经在某个窗格里就切过去，否则开到焦点窗格 */
  openTab(tab: LayoutTab): void
  closeTab(tabId: string): void
  /** 把标签挪到某个窗格（index 默认末尾）并激活；源窗格空了收起 */
  moveTab(tabId: string, toPaneId: PaneId, index?: number): void
  /** 把窗格拆成两个，标签搬进新窗格 */
  splitPane(paneId: PaneId, direction: SplitDirection, tabId: string, placement: 'before' | 'after'): void
  resizeSplit(splitId: string, sizes: number[]): void
  focusTab(tabId: string): void
  focusPane(paneId: PaneId): void
  setDraggingTab(tabId: string | null): void
  retitle(tabId: string, title: string): void
  /** 空白对话的标签绑上它建出来的会话：只填 sessionId 与标题，id 不动 */
  bindTab(tabId: string, sessionId: string, title: string): void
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
    set({ doc, panes: doc.pane, right: doc.right })
    scheduleSave()
  }
  /** 只换窗口区 */
  const commitPanes = (panes: PaneLayout): void => commitDoc(withPaneLayout(get().doc, panes))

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
        // 坏数据在 deserializeLayout 里整份回默认
        const doc = deserializeLayout(await bridge.layout.read())
        set({ doc, panes: doc.pane, right: doc.right, hydrated: true })
      } catch (error) {
        console.warn('[layout] 布局读取失败，改用默认值：', error)
        set({ hydrated: true })
      }
    },

    openTab: (tab) => commitPanes(openTabIn(get().panes, tab)),
    closeTab: (tabId) => commitPanes(closeTabIn(get().panes, tabId)),
    moveTab: (tabId, toPaneId, index) => commitPanes(moveTabIn(get().panes, tabId, toPaneId, index)),
    splitPane: (paneId, direction, tabId, placement) =>
      commitPanes(splitPaneIn(get().panes, paneId, direction, tabId, placement)),
    resizeSplit: (splitId, sizes) => commitPanes(resizeSplitIn(get().panes, splitId, sizes)),
    focusTab: (tabId) => commitPanes(focusTabIn(get().panes, tabId)),
    focusPane: (paneId) => commitPanes(focusPaneIn(get().panes, paneId)),
    setDraggingTab: (tabId) => set({ draggingTabId: tabId }),
    retitle: (tabId, title) => commitPanes(retitleTabIn(get().panes, tabId, title)),
    bindTab: (tabId, sessionId, title) => commitPanes(bindTabIn(get().panes, tabId, sessionId, title)),
    setSidebarView: (view) => commitDoc(setSidebarViewIn(get().doc, view)),
    toggleSidebar: () => commitDoc(toggleSidebarIn(get().doc)),
    setSidebarWidth: (width) => commitDoc(setSidebarWidthIn(get().doc, width)),
    setActivityWidth: (width) => commitDoc(setActivityWidthIn(get().doc, width)),
    setRightSidebarView: (view) => commitDoc(setRightSidebarViewIn(get().doc, view)),
    toggleRightSidebar: () => commitDoc(toggleRightSidebarIn(get().doc)),
    setRightSidebarWidth: (width) => commitDoc(setRightSidebarWidthIn(get().doc, width)),
    setRightActivityWidth: (width) => commitDoc(setRightActivityWidthIn(get().doc, width)),
  }
})
