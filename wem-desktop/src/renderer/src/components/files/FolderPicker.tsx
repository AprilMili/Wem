/**
 * FolderPicker — 工作台头部那个可切换的名字：工作台列的是哪个文件夹，只由它决定
 *
 * 头部只显示名字 + 小箭头（hover 才有底色，没有描边），点了弹这份浮层；没选文件夹时它整个不画，
 * 头部留给空态里的大按钮去引导。列表是打开过的文件夹（最近的在前）；点一个换成它——只影响
 * 工作台自己的文件树与对话列表，窗口区的标签不动。× 从列表移走（不动磁盘），移走的正是选中的
 * 就清空选中；「打开文件夹…」再选一个。
 */

import { useState } from 'react'
import { ChevronDown, FolderOpen, X } from 'lucide-react'
import { fileBaseName } from '@/lib/paths'
import { isElectron } from '@/api/fs'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useFolderStore } from '@/stores/folderStore'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

export function FolderPicker() {
  const dir = useFolderStore((s) => s.dir)
  const recent = useFolderStore((s) => s.recent)
  const setDir = useFolderStore((s) => s.setDir)
  const forget = useFolderStore((s) => s.forget)
  const [open, setOpen] = useState(false)

  // 还没选工作台文件夹：头部不摆「选择文件夹…」占位，空态那边有打开文件夹的按钮
  if (dir === null) return null

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        aria-label="切换工作台文件夹"
        title={dir}
        className="flex min-w-0 shrink-0 cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
      >
        <span className="truncate">{fileBaseName(dir)}</span>
        <ChevronDown className="h-3 w-3 shrink-0" />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 gap-0 p-1">
        {recent.length === 0 && (
          <p className="px-2 py-2 text-xs text-muted-foreground">还没有打开过文件夹</p>
        )}
        <ul>
          {recent.map((candidate) => (
            <li key={candidate} className="flex items-center">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  setOpen(false)
                  setDir(candidate)
                }}
                title={candidate}
                className={`min-w-0 flex-1 justify-start px-2 text-sm font-normal ${
                  candidate === dir ? 'bg-accent text-foreground' : 'text-foreground'
                }`}
              >
                <span className="truncate text-left">{fileBaseName(candidate)}</span>
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                onClick={() => forget(candidate)}
                title="从列表移走"
                aria-label={`从列表移走 ${fileBaseName(candidate)}`}
                className="mr-1 shrink-0 text-muted-foreground hover:text-danger"
              >
                <X className="h-3 w-3" />
              </Button>
            </li>
          ))}
        </ul>
        {isElectron() && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => {
              setOpen(false)
              void pickFolderToOpen()
            }}
            className="mt-1 w-full justify-start gap-2 px-2 text-sm font-normal text-muted-foreground"
          >
            <FolderOpen className="h-3.5 w-3.5 shrink-0" /> 打开文件夹…
          </Button>
        )}
      </PopoverContent>
    </Popover>
  )
}
