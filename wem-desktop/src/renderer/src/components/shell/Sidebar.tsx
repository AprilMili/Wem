/**
 * Sidebar — 左侧侧边栏：显示活动栏选中的那个功能区的视图
 *
 * 视图（doc.sidebar.view）一次一个：个人空间只有「对话」（列的是个人空间路径下的对话）；工作台是
 * 「文件 / 对话」（列的是工作台选中的那个文件夹的），标题旁切换。条目点开是「在焦点窗格开对应标签」——
 * 那是各视图自己调 openTab 的事，本组件只管外壳：标题位（个人空间是名字，工作台是文件夹选择器）、
 * 视图切换、宽度与右边缘的拖动条。折叠不在这里给按钮：点活动栏的当前项就是切换。
 *
 * 折叠是宽度过渡到 0（200ms），不是卸载：里面的内容按展开时的宽度排好不动，收起过程里不重排。
 */

import { useState } from 'react'
import { Plus } from 'lucide-react'
import {
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  WORKBENCH_VIEWS,
  type SidebarView,
} from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { useFolderStore } from '@/stores/folderStore'
import { useResize } from '@/hooks/useResize'
import { newChatIn } from '@/lib/newChat'
import { cn } from '@/lib/cn'
import { Button } from '@/components/ui/button'
import { IconButton } from '@/components/ui/icon-button'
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
  /** 双击拖柄恢复默认宽度 */
  const resetWidth = (): void => {
    setDraggingWidth(null)
    setSidebarWidth(SIDEBAR_DEFAULT_WIDTH)
  }

  const view = sidebar.view
  /** 侧栏头部「新建对话」的归属文件夹：个人空间是个人空间路径，工作台是选中的文件夹 */
  const newChatFolder =
    view === 'personal' ? (personalDir === '' ? null : personalDir) : view === 'sessions' ? workbenchDir : null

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
          {newChatFolder !== null && (
            <IconButton
              aria-label="新建对话"
              title="新建对话"
              onClick={() => newChatIn(newChatFolder)}
            >
              <Plus aria-hidden="true" />
            </IconButton>
          )}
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

        {/* 右缘：整条高度（标题栏下方到窗格底）都能拖，6px 命中区，悬停/拖动中亮 2px ring 引导线；
            双击恢复默认宽度。这一列标 app-no-drag：标题栏那圈 app-region 拖拽区不能把顶部的拖柄吃掉 */}
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
          aria-valuemin={SIDEBAR_MIN_WIDTH}
          aria-valuemax={SIDEBAR_MAX_WIDTH}
          aria-valuenow={Math.round(width)}
          data-resize-handle="sidebar"
          onMouseDown={startResize}
          onDoubleClick={(event) => {
            event.preventDefault()
            resetWidth()
          }}
          title="拖动调整侧边栏宽度"
          className="app-no-drag group absolute inset-y-0 right-0 z-10 w-1.5 cursor-col-resize"
        >
          <span
            aria-hidden="true"
            className={cn(
              'pointer-events-none absolute inset-y-0 right-0 w-0.5 rounded-full bg-ring',
              draggingWidth !== null ? 'opacity-100' : 'opacity-0 transition-opacity group-hover:opacity-100',
            )}
          />
        </div>
      </div>
    </div>
  )
}
