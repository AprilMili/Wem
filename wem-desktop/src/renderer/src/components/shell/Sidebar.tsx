/**
 * Sidebar — 左侧侧边栏：显示活动栏选中的那个功能区的视图
 *
 * 视图（doc.sidebar.view）一次一个：个人空间只有「对话」（列的是个人空间路径下的对话）；工作台是
 * 「文件 / 对话」（列的是工作台选中的那个文件夹的），标题旁切换。条目点开是「在焦点窗格开对应标签」——
 * 那是各视图自己调 openTab 的事，本组件只管外壳：标题位（个人空间是名字，工作台是文件夹选择器）、
 * 视图切换、折叠、宽度与右边缘的拖动条。
 *
 * 折叠是宽度过渡到 0（200ms），不是卸载：里面的内容按展开时的宽度排好不动，收起过程里不重排。
 */

import { useState } from 'react'
import { ChevronLeft } from 'lucide-react'
import { SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, WORKBENCH_VIEWS, type SidebarView } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { useFolderStore } from '@/stores/folderStore'
import { useResize } from '@/hooks/useResize'
import { cn } from '@/lib/cn'
import { Button } from '@/components/ui/button'
import { SessionList } from '@/components/agent/SessionList'
import { FileTree } from '@/components/files/FileTree'
import { FolderPicker } from '@/components/files/FolderPicker'
import { WorkspaceKnowledgeSection } from '@/components/knowledge/WorkspaceKnowledgeSection'

const VIEW_TITLES: Record<SidebarView, string> = {
  personal: '对话',
  files: '文件',
  sessions: '对话',
}

export function Sidebar() {
  const sidebar = useWindowStore((s) => s.doc.sidebar)
  const setSidebarView = useWindowStore((s) => s.setSidebarView)
  const setSidebarWidth = useWindowStore((s) => s.setSidebarWidth)
  const toggleSidebar = useWindowStore((s) => s.toggleSidebar)
  const personalDir = useFolderStore((s) => s.personalDir)
  const workbenchDir = useFolderStore((s) => s.dir)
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

  const view = sidebar.view

  return (
    <div
      data-sidebar="left"
      // 拖动改宽度时不带过渡：200ms 的缓动会让边缘追不上指针
      // 与主区的分界靠背景色差（外壳是 surface，窗口区是 background），不描线
      className={cn(
        'relative shrink-0 overflow-hidden bg-surface',
        draggingWidth === null && 'transition-[width] duration-(--motion-slow)',
      )}
      style={{ width: sidebar.collapsed ? 0 : width }}
    >
      {/* 内容按展开时的宽度排：外层收到 0 的过程里，这里一个字都不挪。
          收起时整块 inert：宽 0 的容器里按 Tab 还能摸到看不见的按钮 */}
      <div className="relative flex h-full flex-col" style={{ width }} inert={sidebar.collapsed}>
        <div className="flex h-9 shrink-0 items-center gap-1 px-2">
          {view === 'personal' ? (
            <span className="min-w-0 shrink-0 truncate text-xs font-medium text-muted-foreground">个人空间</span>
          ) : (
            <FolderPicker />
          )}
          <div className="flex min-w-0 flex-1 items-center justify-end gap-1">
            {view !== 'personal' &&
              WORKBENCH_VIEWS.map((candidate) => (
                <Button
                  key={candidate}
                  variant="ghost"
                  size="xs"
                  onClick={() => setSidebarView(candidate)}
                  className={`shrink-0 ${candidate === view ? 'bg-accent text-foreground' : 'text-muted-foreground'}`}
                >
                  {VIEW_TITLES[candidate]}
                </Button>
              ))}
          </div>
          <Button
            variant="ghost"
            size="icon-xs"
            onClick={toggleSidebar}
            title="收起侧边栏"
            className="shrink-0 text-muted-foreground"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </Button>
        </div>

        <div
          className={`min-h-0 flex-1 [scrollbar-gutter:stable] ${
            view === 'files' ? 'flex flex-col overflow-hidden' : 'overflow-y-auto'
          }`}
        >
          {view === 'personal' && <SessionList folder={personalDir === '' ? null : personalDir} />}
          {view === 'files' && <WorkspaceKnowledgeSection />}
          {view === 'files' && <FileTree />}
          {view === 'sessions' && <SessionList folder={workbenchDir} />}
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
