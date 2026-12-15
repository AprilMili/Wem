/**
 * Sidebar — 左侧侧边栏：列表型的东西住这里，随上下文整体换
 *
 * 在哪个上下文由 contextStore 决定；显示哪个视图由活动栏与这里的切换按钮决定（doc.sidebar.view），
 * 一次一个。个人空间只有「对话」，不用切换；工作台是「文件 / 对话」。当前视图不属于这个上下文时
 * 回落到它的第一个。宽度与折叠位跟着布局一起存，左右两条侧边栏互不影响。
 * 条目点开是「在焦点窗格开对应标签」——那是各视图自己调 openTab 的事，本组件只管外壳：
 * 标题位（个人空间是名字，工作台是切换器）、视图切换、折叠、宽度与右边缘的拖动条。
 *
 * 折叠是宽度过渡到 0（200ms），不是卸载：里面的内容按展开时的宽度排好不动，收起过程里不重排。
 */

import { useState } from 'react'
import { ChevronLeft } from 'lucide-react'
import { SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SIDEBAR_CONTEXT_VIEWS, type SidebarView } from '@/layout/windowModel'
import { useContextStore } from '@/layout/contextStore'
import { useWindowStore } from '@/layout/windowStore'
import { useResize } from '@/hooks/useResize'
import { SessionList } from '@/components/agent/SessionList'
import { FileTree } from './FileTree'
import { WorkbenchSwitcher } from './WorkbenchSwitcher'

const VIEW_TITLES: Record<SidebarView, string> = {
  sessions: '对话',
  files: '文件',
}

export function Sidebar() {
  const sidebar = useWindowStore((s) => s.doc.sidebar)
  const setSidebarView = useWindowStore((s) => s.setSidebarView)
  const setSidebarWidth = useWindowStore((s) => s.setSidebarWidth)
  const toggleSidebar = useWindowStore((s) => s.toggleSidebar)
  const context = useContextStore((s) => s.current)
  /** 拖动过程中的实时宽度：拖完才落进 store（不每帧写盘） */
  const [draggingWidth, setDraggingWidth] = useState<number | null>(null)
  const width = draggingWidth ?? sidebar.width
  const startResize = useResize({
    direction: 'horizontal',
    getInitial: (event) => event.clientX,
    getSize: () => width,
    compute: (start, delta) =>
      Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(start + delta))),
    onMove: setDraggingWidth,
    onEnd: (next) => {
      setDraggingWidth(null)
      setSidebarWidth(next)
    },
  })

  const views = SIDEBAR_CONTEXT_VIEWS[context.kind]
  const view = views.includes(sidebar.view) ? sidebar.view : views[0]

  return (
    <div
      className="relative shrink-0 overflow-hidden border-r border-border-subtle bg-surface-2 transition-[width] duration-200"
      style={{ width: sidebar.collapsed ? 0 : width }}
    >
      {/* 内容按展开时的宽度排：外层收到 0 的过程里，这里一个字都不挪 */}
      <div className="relative flex h-full flex-col" style={{ width }}>
        <div className="flex shrink-0 items-center gap-1 border-b border-border-subtle px-2 py-1">
          {context.kind === 'personal' ? (
            <span className="min-w-0 shrink-0 text-xs font-medium text-muted-foreground">个人空间</span>
          ) : (
            <WorkbenchSwitcher />
          )}
          <div className="flex min-w-0 flex-1 items-center justify-end gap-1">
            {views.length > 1 &&
              views.map((candidate) => (
                <button
                  key={candidate}
                  onClick={() => setSidebarView(candidate)}
                  className={`shrink-0 rounded-sm px-2 py-1 text-xs transition-colors cursor-pointer ${
                    candidate === view
                      ? 'bg-accent text-foreground'
                      : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
                  }`}
                >
                  {VIEW_TITLES[candidate]}
                </button>
              ))}
          </div>
          <button
            onClick={toggleSidebar}
            title="收起侧边栏"
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground cursor-pointer"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto">
          {view === 'sessions' && <SessionList />}
          {view === 'files' && <FileTree />}
        </div>

        {/* 右边缘：拖动改宽度，宽度记进布局配置 */}
        <div
          onMouseDown={startResize}
          title="拖动调整侧边栏宽度"
          className="absolute inset-y-0 right-0 w-1 cursor-col-resize transition-colors hover:bg-primary/40"
        />
      </div>
    </div>
  )
}
