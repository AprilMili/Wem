/**
 * 分区布局的 store
 *
 * 形状与规则都在 regionModel.ts（纯函数）；这里只做两件事：把变更套上去、把结果
 * 写回主进程的本地配置（布局要能重启原样恢复，所以不放 localStorage）。
 */

import { create } from 'zustand'
import { wemBridge } from '@/api/wemBridge'
import {
  type LayoutNode,
  type LayoutTab,
  type SplitDirection,
  closeTab as closeTabIn,
  closeTabsOfWorkspace as closeWorkspaceIn,
  defaultLayout,
  deserializeLayout,
  focusTab as focusTabIn,
  moveTab as moveTabIn,
  openTab as openTabIn,
  resizeSplit,
  retitleTab,
  serializeLayout,
  splitPane as splitPaneIn,
} from './regionModel'

interface RegionStore {
  layout: LayoutNode
  /** 是否已从主进程读过一次（读之前先用默认布局顶着画） */
  hydrated: boolean
  hydrate(): Promise<void>
  openTab(tab: LayoutTab, paneId?: string): void
  closeTab(tabId: string): void
  focusTab(paneId: string, tabId: string): void
  moveTab(tabId: string, toPaneId: string, index?: number): void
  splitPane(paneId: string, direction: SplitDirection, tabId?: string): void
  /** 拆分时新区放在落点那一侧（拖到左边/上边就插在前） */
  splitPaneAt(
    paneId: string,
    direction: SplitDirection,
    tabId: string | undefined,
    placement: 'after' | 'before',
  ): void
  resize(splitId: string, sizes: number[]): void
  retitle(tabId: string, title: string): void
  closeWorkspace(workspace: string): void
  reset(): void
}

/** 写盘去抖：拖分隔条会连发几十次变更，攒 300ms 再落一次 */
const SAVE_DEBOUNCE_MS = 300
let saveTimer: ReturnType<typeof setTimeout> | null = null

function scheduleSave(layout: LayoutNode): void {
  const bridge = wemBridge()
  if (bridge === null) return
  if (saveTimer !== null) clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    saveTimer = null
    bridge.layout.write(serializeLayout(layout)).catch((error: unknown) => {
      console.warn('[layout] 布局保存失败：', error)
    })
  }, SAVE_DEBOUNCE_MS)
}

export const useRegionStore = create<RegionStore>()((set, get) => {
  /** 所有变更的唯一出口：换布局 + 排一次保存 */
  const commit = (next: LayoutNode): void => {
    set({ layout: next })
    scheduleSave(next)
  }

  return {
    layout: defaultLayout(),
    hydrated: false,

    async hydrate() {
      const bridge = wemBridge()
      if (bridge === null) {
        set({ hydrated: true })
        return
      }
      try {
        const raw = await bridge.layout.read()
        set({ layout: deserializeLayout(raw), hydrated: true })
      } catch (error) {
        // 读不出来就用默认布局：界面照常能用，失败留痕
        console.warn('[layout] 布局读取失败，改用默认布局：', error)
        set({ hydrated: true })
      }
    },

    openTab: (tab, paneId) => commit(openTabIn(get().layout, tab, paneId)),
    closeTab: (tabId) => commit(closeTabIn(get().layout, tabId)),
    focusTab: (paneId, tabId) => commit(focusTabIn(get().layout, paneId, tabId)),
    moveTab: (tabId, toPaneId, index) => commit(moveTabIn(get().layout, tabId, toPaneId, index)),
    splitPane: (paneId, direction, tabId) => commit(splitPaneIn(get().layout, paneId, direction, tabId)),
    splitPaneAt: (paneId, direction, tabId, placement) =>
      commit(splitPaneIn(get().layout, paneId, direction, tabId, placement)),
    resize: (splitId, sizes) => commit(resizeSplit(get().layout, splitId, sizes)),
    retitle: (tabId, title) => commit(retitleTab(get().layout, tabId, title)),
    closeWorkspace: (workspace) => commit(closeWorkspaceIn(get().layout, workspace)),
    reset: () => commit(defaultLayout()),
  }
})

/** 给非组件代码用（文件树、命令面板这些直接开标签的地方） */
export function openLayoutTab(tab: LayoutTab, paneId?: string): void {
  useRegionStore.getState().openTab(tab, paneId)
}
