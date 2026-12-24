/**
 * KnowledgeSwitcher — 知识库面板树顶的切换列表：打开着的知识库全列出来，点一个换它
 *
 * 全局那个（个人空间路径下）排最前，其余是工作台里的；每项写名字和归属（全局，或者它所在的文件夹），
 * 当前选中的高亮。底下一项「初始化知识库…」调 onInit 开新建的弹框——目标永远是当前工作台文件夹
 * （folderStore.dir），没选文件夹时禁用并说明。
 */

import { useState } from 'react'
import { BookOpen, ChevronDown, Plus } from 'lucide-react'
import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { scopeLabel } from './labels'

export function KnowledgeSwitcher({ onInit }: { onInit(): void }) {
  const list = useWorkspaceStore((s) => s.list)
  const current = useWorkspaceStore((s) => s.current)
  const select = useWorkspaceStore((s) => s.select)
  const workbench = useFolderStore((s) => s.dir)
  const [open, setOpen] = useState(false)
  const selected = list.find((base) => base.id === current) ?? null

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        title={selected?.root ?? '还没有打开知识库'}
        className="flex min-w-0 flex-1 items-center gap-1.5 rounded-sm px-1.5 py-1 text-sm font-medium transition-colors hover:bg-foreground/[0.06] cursor-pointer"
      >
        <BookOpen className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 truncate">{selected === null ? '还没有知识库' : selected.name}</span>
        {selected !== null && (
          <span className="shrink-0 text-xs font-normal text-muted-foreground">· {scopeLabel(selected)}</span>
        )}
        <ChevronDown className="h-3 w-3 shrink-0 text-muted-foreground" />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 gap-0 p-1">
        {list.length === 0 ? (
          <p className="px-2 py-2 text-xs text-muted-foreground">还没有打开任何知识库</p>
        ) : (
          <ul>
            {list.map((base) => (
              <li key={base.id}>
                <button
                  onClick={() => {
                    setOpen(false)
                    select(base.id)
                  }}
                  title={base.root}
                  className={`flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left text-sm transition-colors cursor-pointer ${
                    base.id === current
                      ? 'bg-accent text-foreground'
                      : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
                  }`}
                >
                  <span className="min-w-0 flex-1 truncate">{base.name}</span>
                  <span className="shrink-0 text-xs text-muted-foreground">{scopeLabel(base)}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
        <div className="mt-1 border-t border-border-subtle pt-1">
          <button
            disabled={workbench === null}
            title={workbench ?? undefined}
            onClick={() => {
              setOpen(false)
              onInit()
            }}
            className="flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left text-sm text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground cursor-pointer disabled:pointer-events-none disabled:opacity-50"
          >
            <Plus className="h-3.5 w-3.5 shrink-0" /> 初始化知识库…
          </button>
          {workbench === null && (
            <p className="px-2 pb-1 text-xs leading-relaxed text-muted-foreground">
              先在左侧的工作台里选一个文件夹，新的知识库会建在它下面
            </p>
          )}
        </div>
      </PopoverContent>
    </Popover>
  )
}
