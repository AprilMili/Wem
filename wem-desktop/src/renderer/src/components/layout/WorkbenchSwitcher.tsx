/**
 * WorkbenchSwitcher — 工作台侧边栏的标题位：当前工作台的名字，点开是打开过的工作台列表
 *
 * 列表来自 contextStore.workbenches（最近的在前）；点一个切过去，× 从列表移走（不动磁盘）；
 * 「打开文件夹…」再开一个。还没选文件夹的工作台，这里只显示「工作台」两个字。
 */

import { useState } from 'react'
import { ChevronDown, FolderOpen, X } from 'lucide-react'
import { fileBaseName } from '@/api/fileKind'
import { isElectron } from '@/api/fs'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { enterContext } from '@/lib/enterContext'
import { useContextStore } from '@/layout/contextStore'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

export function WorkbenchSwitcher() {
  const current = useContextStore((s) => s.current)
  const workbenches = useContextStore((s) => s.workbenches)
  const [open, setOpen] = useState(false)
  const folder = current.kind === 'workbench' ? current.folder : undefined

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        title={folder ?? '工作台'}
        className="flex min-w-0 shrink-0 items-center gap-1 rounded px-1 py-0.5 text-[11px] font-medium text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
      >
        <span className="truncate">{folder === undefined ? '工作台' : fileBaseName(folder)}</span>
        <ChevronDown className="h-3 w-3 shrink-0" />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 gap-0 p-1">
        {workbenches.length === 0 && (
          <p className="px-2 py-1.5 text-xs text-muted-foreground">还没有打开过工作台</p>
        )}
        <ul>
          {workbenches.map((candidate) => (
            <li
              key={candidate}
              className={`group flex items-center rounded ${
                candidate === folder ? 'bg-accent text-foreground' : 'hover:bg-accent/40'
              }`}
            >
              <button
                onClick={() => {
                  setOpen(false)
                  void enterContext({ kind: 'workbench', folder: candidate })
                }}
                title={candidate}
                className="min-w-0 flex-1 truncate px-2 py-1.5 text-left text-sm cursor-pointer"
              >
                {fileBaseName(candidate)}
              </button>
              <button
                onClick={() => useContextStore.getState().closeWorkbench(candidate)}
                title="从列表移走"
                className="mr-1 shrink-0 rounded p-1 text-muted-foreground opacity-0 hover:bg-accent hover:text-foreground group-hover:opacity-100 cursor-pointer"
              >
                <X className="h-3 w-3" />
              </button>
            </li>
          ))}
        </ul>
        {isElectron() && (
          <button
            onClick={() => {
              setOpen(false)
              void pickFolderToOpen()
            }}
            className="mt-1 flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
          >
            <FolderOpen className="h-3.5 w-3.5 shrink-0" /> 打开文件夹…
          </button>
        )}
      </PopoverContent>
    </Popover>
  )
}
