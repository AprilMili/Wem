/**
 * RightActivityBar — 右侧活动栏：跟着当前内容走的参考视图
 *
 * 现在只有知识库一项——唯一「已经能用、值得常驻在右边」的东西。
 * 点一下拉开右侧边栏看它，再点一下收起。开合按上下文各记各的。
 */

import { BookOpen } from 'lucide-react'
import { useWindowStore } from '@/layout/windowStore'
import { ActivityRail, type RailItem } from './ActivityRail'

export function RightActivityBar() {
  const right = useWindowStore((s) => s.right)
  const width = useWindowStore((s) => s.doc.rightActivityWidth)
  const setRightActivityWidth = useWindowStore((s) => s.setRightActivityWidth)
  const setRightSidebarView = useWindowStore((s) => s.setRightSidebarView)
  const toggleRightSidebar = useWindowStore((s) => s.toggleRightSidebar)

  const items: RailItem[] = [
    {
      id: 'knowledge',
      label: '知识库',
      icon: BookOpen,
      lit: !right.collapsed,
      hint: right.collapsed ? '展开右侧边栏' : undefined,
      onClick: () => (right.collapsed ? setRightSidebarView('knowledge') : toggleRightSidebar()),
    },
  ]

  return <ActivityRail side="right" items={items} width={width} onWidthChange={setRightActivityWidth} />
}
