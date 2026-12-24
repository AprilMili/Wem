/**
 * RightSidebar — 右侧侧边栏：跟着当前内容走的参考视图，现在只有知识库
 *
 * 显示哪个视图、开没开由当前上下文记着（ContextLayout.right）；宽度是全局的尺寸，左边缘可拖。
 * 收起是宽度过渡到 0（200ms），收起后只剩右侧活动栏。与左侧边栏互不影响，可以同时展开。
 */

import { useState } from 'react'
import { RIGHT_SIDEBAR_MAX_WIDTH, RIGHT_SIDEBAR_MIN_WIDTH } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useResize } from '@/hooks/useResize'
import { cn } from '@/lib/cn'
import { DocumentTree } from '@/components/knowledge/DocumentTree'
import { RightKnowledgeMenuContent } from '@/components/knowledge/knowledgeContextMenu'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'

export function RightSidebar() {
  const right = useWindowStore((s) => s.right)
  const width = useWindowStore((s) => s.doc.rightSidebarWidth)
  const setRightSidebarWidth = useWindowStore((s) => s.setRightSidebarWidth)

  /** 全局知识库的根目录：面板空白处右键「复制路径」复制它 */
  const root = useWorkspaceStore((s) => s.root)
  /** 拖动过程中的实时宽度：拖完才落进 store（不每帧写盘） */
  const [draggingWidth, setDraggingWidth] = useState<number | null>(null)
  const current = draggingWidth ?? width
  const startResize = useResize({
    direction: 'horizontal',
    getInitial: (event) => event.clientX,
    getSize: () => current,
    // 左边缘：往右拖是变窄
    compute: (start, delta) =>
      Math.min(RIGHT_SIDEBAR_MAX_WIDTH, Math.max(RIGHT_SIDEBAR_MIN_WIDTH, Math.round(start - delta))),
    onMove: setDraggingWidth,
    onEnd: (next) => {
      setDraggingWidth(null)
      setRightSidebarWidth(next)
    },
  })

  return (
    <div
      data-sidebar="right"
      // 拖动改宽度时不带过渡：边缘要跟着指针走
      className={cn(
        'relative shrink-0 overflow-hidden bg-surface',
        draggingWidth === null && 'transition-[width] duration-(--motion-slow)',
      )}
      style={{ width: right.collapsed ? 0 : current }}
    >
      {/* 内容按展开时的宽度排：外层收到 0 的过程里，这里一个字都不挪；收起时 inert，Tab 进不来 */}
      <div className="relative flex h-full flex-col" style={{ width: current }} inert={right.collapsed}>
        {/* 面板空白处（文档行有自己的菜单）：刷新知识库列表、复制全局知识库路径 */}
        <ContextMenu>
          <ContextMenuTrigger
            render={
              <div
                tabIndex={-1}
                className="min-h-0 flex-1 overflow-y-auto outline-none [scrollbar-gutter:stable]"
              />
            }
          >
            {right.view === 'knowledge' && <DocumentTree />}
          </ContextMenuTrigger>
          <RightKnowledgeMenuContent
            root={root}
            onRefresh={() => {
              void useWorkspaceStore.getState().refresh().catch((cause: unknown) => {
                console.warn('[knowledge] 刷新知识库失败：', cause)
              })
            }}
          />
        </ContextMenu>

        {/* 左边缘：拖动改宽度，宽度记进布局配置 */}
        <div
          onMouseDown={startResize}
          title="拖动调整宽度"
          className="absolute inset-y-0 left-0 w-1 cursor-col-resize transition-colors hover:bg-primary/40"
        />
      </div>
    </div>
  )
}
