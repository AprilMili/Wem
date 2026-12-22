/**
 * ActivityBar — 左侧活动栏：去哪个功能区。个人空间 / 工作台，底部设置
 *
 * 活动栏是「去哪个功能区」，视图是「进去之后看什么」——视图住侧边栏里，不挤到活动栏：
 *  - 个人空间 → 左侧边栏显示个人空间的对话；
 *  - 工作台 → 左侧边栏显示文件 + 这个文件夹的对话（侧边栏自己切）；
 *  - 点它只换左侧边栏显示什么，窗口区的标签与分屏一律不动；侧边栏收起时点哪个就展开并切到那个功能区。
 * 最底下的设置弹设置对话框（由 App 持有，汉堡菜单与 Ctrl+, 也要开它）。
 * 轨本身在 ActivityRail；这里只决定放哪几项。
 */

import { FolderTree, Settings, UserRound } from 'lucide-react'
import { ACTIVITY_LABEL_THRESHOLD, type SidebarView } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { ActivityRail, RailButton, type RailItem } from './ActivityRail'

/** 功能区：进去先进哪个视图；高亮看侧边栏此刻的视图属不属于它 */
const ENTRIES: Array<{ id: string; label: string; icon: RailItem['icon']; view: SidebarView; owns(view: SidebarView): boolean }> = [
  { id: 'personal', label: '个人空间', icon: UserRound, view: 'personal', owns: (view) => view === 'personal' },
  { id: 'workbench', label: '工作台', icon: FolderTree, view: 'files', owns: (view) => view !== 'personal' },
]

export function ActivityBar({
  settingsOpen,
  onOpenSettings,
}: {
  settingsOpen: boolean
  onOpenSettings(): void
}) {
  const sidebar = useWindowStore((s) => s.doc.sidebar)
  const activityWidth = useWindowStore((s) => s.doc.activityWidth)
  const setActivityWidth = useWindowStore((s) => s.setActivityWidth)
  const setSidebarView = useWindowStore((s) => s.setSidebarView)
  const showLabels = activityWidth >= ACTIVITY_LABEL_THRESHOLD

  const items: RailItem[] = ENTRIES.map((entry) => ({
    id: entry.id,
    label: entry.label,
    icon: entry.icon,
    lit: !sidebar.collapsed && entry.owns(sidebar.view),
    hint: sidebar.collapsed ? '展开侧边栏' : undefined,
    // setSidebarView 自己会把收着的展开；窗口区不碰
    onClick: () => setSidebarView(entry.view),
  }))

  return (
    <ActivityRail
      side="left"
      items={items}
      width={activityWidth}
      onWidthChange={setActivityWidth}
      footer={
        <RailButton
          showLabels={showLabels}
          item={{ id: 'settings', label: '设置', icon: Settings, lit: settingsOpen, onClick: onOpenSettings }}
        />
      }
    />
  )
}
