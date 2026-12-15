/**
 * 编辑页自己的停靠面板：左边「大纲」（当前文档的标题树），右边「搜索」（正文查找），都跟着这篇文档走。
 * 位置记在 localStorage；读出来的布局先按现有的面板 id 过一遍，旧配置里已经不存在的面板不占位，
 * 新加的面板回到它的默认侧。
 */
import { useCallback, useState } from 'react'
import { ListTree, Search } from 'lucide-react'
import type { DockItemDef, DockLayout } from './EditorDock'
import { OutlinePanel } from './OutlinePanel'
import { SearchPanel } from './SearchPanel'

const STORAGE_KEY = 'wem-editor-dock-layout'

const DOCK_ITEMS: DockItemDef[] = [
  { id: 'outline', title: '大纲', icon: ListTree, renderContent: () => <OutlinePanel /> },
  { id: 'search', title: '搜索', icon: Search, renderContent: () => <SearchPanel /> },
]

const DEFAULT_LAYOUT: DockLayout = { left: ['outline'], right: ['search'] }

const ITEM_IDS = new Set(DOCK_ITEMS.map((item) => item.id))

/** 存下来的布局里只认现有的面板，一个面板也只能待在一侧；没出现过的面板回到它的默认侧。 */
function readLayout(): DockLayout {
  let raw: unknown
  try {
    raw = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null')
  } catch {
    return DEFAULT_LAYOUT
  }
  if (typeof raw !== 'object' || raw === null) return DEFAULT_LAYOUT
  const { left, right } = raw as Record<string, unknown>
  const seen = new Set<string>()
  const side = (ids: unknown): string[] => {
    if (!Array.isArray(ids)) return []
    const kept: string[] = []
    for (const id of ids) {
      if (typeof id !== 'string' || !ITEM_IDS.has(id) || seen.has(id)) continue
      seen.add(id)
      kept.push(id)
    }
    return kept
  }
  const kept: DockLayout = { left: side(left), right: side(right) }
  const placed = new Set([...kept.left, ...kept.right])
  for (const sideName of ['left', 'right'] as const) {
    for (const id of DEFAULT_LAYOUT[sideName]) {
      if (!placed.has(id)) kept[sideName].push(id)
    }
  }
  return kept
}

export function useEditorDock() {
  const [layout, setLayoutState] = useState<DockLayout>(readLayout)

  const setLayout = useCallback((next: DockLayout) => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next))
    } catch {
      // 存不进去只是下次打开页面不记得这次的位置，这一次照常用
    }
    setLayoutState(next)
  }, [])

  return { items: DOCK_ITEMS, layout, setLayout }
}