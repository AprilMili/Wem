/**
 * WorkspaceKnowledgeSection — 左侧工作台侧边栏的上半段：当前工作台里的知识库入口
 *
 * 工作台里发现的（含嵌套的）知识库都列在这里；每个是一个可展开的专门入口，展开后复用
 * KnowledgeDocumentTree 画那个库的文档树（句柄是它自己的）。一个知识库都没有时，
 * 这里给出「初始化知识库…」入口。
 * 展开状态按知识库根记在模块级表里（折叠与否切走再回来还在）；当前焦点标签属于哪个库，哪条的底色就亮。
 */

import { useMemo, useReducer, useState } from 'react'
import { BookOpen, BookPlus, ChevronRight, Plus } from 'lucide-react'
import { activeTab } from '@/layout/windowModel'
import { fileBaseName, sameFolder } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { basesInWorkbench, workbenchRelativeLabel } from '@/stores/knowledgeBases'
import { Button } from '@/components/ui/button'
import { InitKnowledgeDialog } from './InitKnowledgeDialog'
import { KnowledgeDocumentTree } from './DocumentTree'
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
      <div className="flex shrink-0 items-center justify-between gap-1 px-2 pb-1 pt-2">
        <span className="text-xs font-medium text-muted-foreground">知识库</span>
        {bases.length > 0 && (
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="text-muted-foreground"
            title={`在「${fileBaseName(workbench)}」下初始化知识库`}
            onClick={() => setInitOpen(true)}
          >
            <Plus /> 初始化
          </Button>
        )}
      </div>

      {bases.length === 0 ? (
        <div className="flex flex-col gap-2 px-2 pb-2">
          <p className="text-xs leading-relaxed text-muted-foreground">
            这个工作台里还没有知识库。初始化一个，它的文档会列在这里，文件树里不再重复列它。
          </p>
          <Button type="button" size="sm" className="self-start" onClick={() => setInitOpen(true)}>
            <BookPlus /> 初始化知识库…
          </Button>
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
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    aria-expanded={!collapsed}
                    title={base.root}
                    onClick={() => toggle(base.root)}
                    className={`h-auto w-full justify-start gap-1.5 px-1.5 py-1.5 text-sm font-normal ${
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
                  {!collapsed && (
                    <div className="ml-3">
                      <KnowledgeDocumentTree workspace={base.id} root={base.root} compact />
                    </div>
                  )}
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