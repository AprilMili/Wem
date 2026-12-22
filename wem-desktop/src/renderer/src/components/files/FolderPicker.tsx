/**
 * FolderPicker — 工作台视图顶部的文件夹选择器：工作台列的是哪个文件夹，只由它决定
 *
 * 列表是打开过的文件夹（最近的在前）；点一个换成它——只影响工作台自己的文件树与对话列表，
 * 窗口区的标签不动。× 从列表移走（不动磁盘），移走的正是选中的就清空选中；「打开文件夹…」再选一个。
 */

import { useState } from 'react'
import { ChevronDown, FolderOpen, X } from 'lucide-react'
import { fileBaseName } from '@/lib/paths'
import { isElectron } from '@/api/fs'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useFolderStore } from '@/stores/folderStore'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

export function FolderPicker() {
  const dir = useFolderStore((s) => s.dir)
  const recent = useFolderStore((s) => s.recent)
  const setDir = useFolderStore((s) => s.setDir)
  const forget = useFolderStore((s) => s.forget)
  const [open, setOpen] = useState(false)

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        title={dir ?? '选一个文件夹'}
        className="flex min-w-0 shrink-0 items-center gap-1 rounded-sm px-2 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground cursor-pointer"
      >
        <span className="truncate">{dir === null ? '选择文件夹…' : fileBaseName(dir)}</span>
        <ChevronDown className="h-3 w-3 shrink-0" />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 gap-0 p-1">
        {recent.length === 0 && (
          <p className="px-2 py-2 text-xs text-muted-foreground">还没有打开过文件夹</p>
        )}
        <ul>
          {recent.map((candidate) => (
            <li
              key={candidate}
              className={`group flex items-center rounded-sm transition-colors ${
                candidate === dir ? 'bg-accent text-foreground' : 'hover:bg-foreground/[0.06]'
              }`}
            >
              <button
                onClick={() => {
                  setOpen(false)
                  setDir(candidate)
                }}
                title={candidate}
                className="min-w-0 flex-1 truncate px-2 py-2 text-left text-sm cursor-pointer"
              >
                {fileBaseName(candidate)}
              </button>
              <button
                onClick={() => forget(candidate)}
                title="从列表移走"
                className="mr-1 shrink-0 rounded-sm p-1 text-muted-foreground opacity-0 transition-opacity hover:bg-foreground/10 hover:text-foreground group-hover:opacity-100 cursor-pointer"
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
            className="mt-1 flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left text-sm text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground cursor-pointer"
          >
            <FolderOpen className="h-3.5 w-3.5 shrink-0" /> 打开文件夹…
          </button>
        )}
      </PopoverContent>
    </Popover>
  )
}
