/**
 * WorkspaceKnowledgeSection — 左侧工作台侧边栏的上半段：当前工作台里的知识库入口
 *
 * 工作台里发现的（含嵌套的）知识库都列在这里；每个是一个可展开的专门入口，展开后复用
 * KnowledgeDocumentTree 画那个库的文档树（句柄是它自己的）。一个知识库都没有时，
 * 这里给出「初始化知识库…」入口。
 * 展开状态按知识库根记在模块级表里（折叠与否切走再回来还在）；当前焦点标签属于哪个库，哪条的底色就亮。
 */

import { useMemo, useReducer, useState } from 'react'
import { BookOpen, BookPlus, ChevronRight } from 'lucide-react'
import { activeTab } from '@/layout/windowModel'
import { fileBaseName, sameFolder } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { basesInWorkbench, workbenchRelativeLabel } from '@/stores/knowledgeBases'
import { Button } from '@/components/ui/button'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { IconButton } from '@/components/ui/icon-button'
import { InitKnowledgeDialog } from './InitKnowledgeDialog'
import { KnowledgeDocumentTree } from './DocumentTree'
import { WorkspaceKnowledgeMenuContent } from './knowledgeContextMenu'
import { isKnowledgeCollapsed, setKnowledgeCollapsed } from './workspaceKnowledgeFold'

export function WorkspaceKnowledgeSection() {
  const workbench = useFolderStore((s) => s.dir)
  const list = useWorkspaceStore((s) => s.list)
  const active = useWindowStore((s) => activeTab(s.panes))
  const [, bumpFold] = useReducer((value: number) => value + 1, 0)
  const [initOpen, setInitOpen] = useState(false)
  const bases = useMemo(() => basesInWorkbench(list, workbench), [list, workbench])
  const activeRoot =
    active !== null && active.kind === 'note' && active.workspaceRoot !== undefined ? active.workspaceRoot : null

  if (workbench === null) return null

  const toggle = (root: string): void => {
    setKnowledgeCollapsed(root, !isKnowledgeCollapsed(root))
    bumpFold()
  }

  return (
    <section
      aria-label="工作台知识库"
      data-section="workspace-knowledge"
      className="flex max-h-96 shrink-0 flex-col bg-background/40"
    >
      {/* 区头右键：初始化 / 刷新 / 复制路径（工作台文件夹） */}
      <ContextMenu>
        <ContextMenuTrigger
          render={
            <div
              tabIndex={-1}
              className="flex shrink-0 items-center justify-between gap-1 px-2 pb-1 pt-2 outline-none"
            />
          }
        >
          <span className="text-xs font-medium text-muted-foreground">知识库</span>
          {bases.length > 0 ? (
            <IconButton
              aria-label={`在「${fileBaseName(workbench)}」下初始化知识库`}
              title={`在「${fileBaseName(workbench)}」下初始化知识库`}
              onClick={() => setInitOpen(true)}
            >
              <BookPlus aria-hidden="true" />
            </IconButton>
          ) : (
            <Button
              type="button"
              variant="ghost"
              size="xs"
              aria-label={`在「${fileBaseName(workbench)}」下初始化知识库`}
              onClick={() => setInitOpen(true)}
              className="text-muted-foreground"
            >
              <BookPlus aria-hidden="true" /> 初始化知识库…
            </Button>
          )}
        </ContextMenuTrigger>
        <WorkspaceKnowledgeMenuContent
          root={workbench}
          onInit={() => setInitOpen(true)}
          onRefresh={() => {
            void useWorkspaceStore.getState().discover(workbench).catch((cause: unknown) => {
              console.warn('[knowledge] 重新扫描知识库失败：', cause)
            })
          }}
        />
      </ContextMenu>

      {bases.length === 0 ? (
        <div className="px-2 pb-2">
          <p className="text-xs leading-relaxed text-muted-foreground">
            这个工作台里还没有知识库。初始化一个，它的文档会列在这里，文件树里不再重复列它。
          </p>
        </div>
      ) : (
        <div className="min-h-0 overflow-y-auto px-1.5 pb-1.5">
          <ul aria-label="工作台里的知识库" className="flex flex-col gap-0.5">
            {bases.map((base) => {
              const collapsed = isKnowledgeCollapsed(base.root)
              const relative = workbenchRelativeLabel(base, workbench)
              const isActiveBase = activeRoot !== null && sameFolder(activeRoot, base.root)
              return (
                <li key={base.id}>
                  <KnowledgeDocumentTree
                    workspace={base.id}
                    root={base.root}
                    compact
                    collapsed={collapsed}
                    header={
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        aria-expanded={!collapsed}
                        data-base-root={base.root}
                        onClick={() => toggle(base.root)}
                        className={`h-8 w-full justify-start gap-1.5 px-1.5 text-sm font-normal ${
                          isActiveBase ? 'bg-accent text-foreground' : 'text-foreground'
                        }`}
                      >
                        <ChevronRight
                          className={`size-3 shrink-0 text-muted-foreground transition-transform ${
                            collapsed ? '' : 'rotate-90'
                          }`}
                        />
                        <BookOpen className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="min-w-0 flex-1 truncate text-left">{base.name}</span>
                        {relative !== base.root && relative !== base.name && (
                          <span
                            className="max-w-24 shrink-0 truncate text-xs font-normal text-muted-foreground"
                            title={relative}
                          >
                            {relative}
                          </span>
                        )}
                      </Button>
                    }
                  />
                </li>
              )
            })}
          </ul>
        </div>
      )}

      {initOpen && <InitKnowledgeDialog folder={workbench} onClose={() => setInitOpen(false)} />}
    </section>
  )
}