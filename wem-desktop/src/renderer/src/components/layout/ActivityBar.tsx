/**
 * ActivityBar — 左侧活动栏：两个上下文入口 + 底部的设置
 *
 * 个人空间与工作台是两个上下文：点一下切过去，侧边栏与窗口区的标签整体换成那个上下文的
 * （lib/enterContext）；高亮看此刻在哪个上下文。工作台还没打开过任何文件夹时点它，进去再选文件夹。
 * 侧边栏收起时这条轨就是唯一能把它拉回来的地方：收着的时候点任何一个入口都先展开，再切；
 * 展开着的时候点当前这个上下文的入口才是收起（与右侧活动栏一个规矩）。
 * 最底下的设置弹设置对话框（由 App 持有，汉堡菜单与 Ctrl+, 也要开它）。
 * 轨本身在 ActivityRail；这里只决定放哪几项。
 */

import { FolderTree, Settings, UserRound } from 'lucide-react'
import { ACTIVITY_LABEL_THRESHOLD, SIDEBAR_CONTEXT_VIEWS } from '@/layout/windowModel'
import type { ContextKind } from '@/layout/contextModel'
import { useContextStore } from '@/layout/contextStore'
import { useWindowStore } from '@/layout/windowStore'
import { enterContext } from '@/lib/enterContext'
import { ActivityRail, RailButton, type RailItem } from './ActivityRail'

const ITEMS: Array<{ kind: ContextKind; label: string; icon: RailItem['icon'] }> = [
  { kind: 'personal', label: '个人空间', icon: UserRound },
  { kind: 'workbench', label: '工作台', icon: FolderTree },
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
  const toggleSidebar = useWindowStore((s) => s.toggleSidebar)
  const current = useContextStore((s) => s.current)
  const workbenches = useContextStore((s) => s.workbenches)

  /** 点入口：个人空间直接切；工作台回到最近打开的那个，一个都没有就进去再选 */
  const openContext = (kind: ContextKind): void => {
    void enterContext(kind === 'personal' ? { kind: 'personal' } : { kind: 'workbench', folder: workbenches[0] })
  }

  const items: RailItem[] = ITEMS.map((item) => ({
    ...item,
    id: item.kind,
    lit: !sidebar.collapsed && current.kind === item.kind,
    hint: sidebar.collapsed ? '展开侧边栏' : undefined,
    onClick: () => {
      if (sidebar.collapsed) {
        setSidebarView(SIDEBAR_CONTEXT_VIEWS[item.kind][0])
        openContext(item.kind)
      } else if (current.kind === item.kind) {
        toggleSidebar()
      } else {
        openContext(item.kind)
      }
    },
  }))

  return (
    <ActivityRail
      side="left"
      items={items}
      width={activityWidth}
      onWidthChange={setActivityWidth}
      footer={
        <RailButton
          showLabels={activityWidth >= ACTIVITY_LABEL_THRESHOLD}
          item={{ id: 'settings', label: '设置', icon: Settings, lit: settingsOpen, onClick: onOpenSettings }}
        />
      }
    />
  )
}
