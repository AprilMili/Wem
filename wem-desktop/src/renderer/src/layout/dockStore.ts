/**
 * 右侧标签区的 store
 *
 * 形状与规则全在 dockModel.ts（纯函数）；这里只做两件事：把变更套上去、把结果
 * 写回主进程的本地配置——布局要能重启原样恢复，所以不放 localStorage。
 */

import { create } from 'zustand'
import {
  type DockLayout,
  type DockTab,
  defaultDockLayout,
  deserializeDockLayout,
  moveTab,
  selectTab as selectTabInLayout,
  serializeDockLayout,
  setDockCollapsed,
  setDockWidth,
  setRegionSize,
  splitRegion,
} from './dockModel'
import { wemBridge } from '@/api/wemBridge'

interface DockStore {
  layout: DockLayout
  /** 是否已从主进程读过一次（读之前先用默认布局顶着画） */
  hydrated: boolean
  hydrate(): Promise<void>
  dropTab(tab: DockTab, toRegionId: string): void
  splitAtRegion(tab: DockTab, fromRegionId: string): void
  selectTab(regionId: string, tab: DockTab): void
  applySizes(sizes: number[]): void
  setWidth(width: number): void
  toggleCollapsed(): void
  resetLayout(): void
}

/**
 * 写盘去抖：拖分隔条会连发几十次变更，攒 300ms 再落一次。
 * 保存失败只留痕（布局丢了不影响干活，但要知道丢了）。
 */
const SAVE_DEBOUNCE_MS = 300
let saveTimer: ReturnType<typeof setTimeout> | null = null

function scheduleSave(layout: DockLayout): void {
  const bridge = wemBridge()
  if (bridge === null) return
  if (saveTimer !== null) clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    saveTimer = null
    bridge.layout.write(serializeDockLayout(layout)).catch((error: unknown) => {
      console.warn('[dock] 布局保存失败：', error)
    })
  }, SAVE_DEBOUNCE_MS)
}

export const useDockStore = create<DockStore>()((set, get) => {
  /** 所有变更的唯一出口：换布局 + 排一次保存 */
  const commit = (next: DockLayout): void => {
    set({ layout: next })
    scheduleSave(next)
  }

  return {
    layout: defaultDockLayout(),
    hydrated: false,

    async hydrate() {
      const bridge = wemBridge()
      if (bridge === null) {
        set({ hydrated: true })
        return
      }
      try {
        const raw = await bridge.layout.read()
        set({ layout: deserializeDockLayout(raw), hydrated: true })
      } catch (error) {
        // 读不出来就用默认布局：界面照常能用，失败留痕
        console.warn('[dock] 布局读取失败，改用默认布局：', error)
        set({ hydrated: true })
      }
    },

    dropTab: (tab, toRegionId) => commit(moveTab(get().layout, tab, toRegionId)),
    splitAtRegion: (tab, fromRegionId) => commit(splitRegion(get().layout, tab, fromRegionId)),
    selectTab: (regionId, tab) => commit(selectTabInLayout(get().layout, regionId, tab)),

    applySizes: (sizes) => {
      let next = get().layout
      next.regions.forEach((region, index) => {
        const size = sizes[index]
        if (typeof size === 'number') next = setRegionSize(next, region.id, size)
      })
      commit(next)
    },

    setWidth: (width) => commit(setDockWidth(get().layout, width)),
    toggleCollapsed: () => commit(setDockCollapsed(get().layout, !get().layout.collapsed)),
    resetLayout: () => commit(defaultDockLayout()),
  }
})
