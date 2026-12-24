/**
 * Breadcrumb — 文件标签头部的路径面包屑：工作台名 › 文件夹 › … › 文件名
 *
 * 第一段是工作台（当前文件夹）的名字，最后一段是当前文件，只高亮、不可点。中间每一段文件夹可点：
 * 点了把左侧栏切到文件视图，让文件树展开到那个文件夹并滚到可见（复用 FileTree 的展开/滚动），
 * 不换工作台，也不把用户交给系统的资源管理器。只读查看的外部文件夹不在工作树里时退回「换工作台」。
 * 放不下时从中间折：保留首尾两段，中间的文件夹收进「…」菜单里，逐级折到放得下为止。
 * 换文件时调用方要换 key：折掉的数量从新文件重算。
 */

import { Fragment, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { ChevronRight, MoreHorizontal } from 'lucide-react'
import { fileBaseName, joinSegments, relativeSegments, sameFolder } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { revealFolderInFileTree } from './FileTree'
import { BreadcrumbSegmentMenu } from './breadcrumbContextMenu'

/** 点文件夹段：切到文件视图，在文件树里展开到它并滚到可见；外部只读目录退回「换工作台」 */
function revealFolder(folder: string | null, target: string): void {
  if (folder === null) return
  const workbench = useFolderStore.getState().dir
  const windowState = useWindowStore.getState()
  windowState.setSidebarView('files')
  if (workbench !== null && sameFolder(workbench, folder)) {
    revealFolderInFileTree(folder, target)
    return
  }
  // 只读查看的文件按它自己的文件夹读：不在当前工作树里，把工作台换成它才有一棵树可展开
  useFolderStore.getState().setDir(folder)
  revealFolderInFileTree(folder, folder)
}

export function Breadcrumb({ folder, filePath }: { folder: string | null; filePath: string }) {
  const segments = folder === null ? null : relativeSegments(folder, filePath)
  const directories = segments?.slice(0, -1) ?? []
  const file = segments === null ? fileBaseName(filePath) : (segments[segments.length - 1] ?? fileBaseName(filePath))
  /** 从中间折掉的前段文件夹数：0 是都不折，上限是目录总数（只剩工作台名与文件名） */
  const [hiddenCount, setHiddenCount] = useState(0)
  const container = useRef<HTMLElement>(null)
  const lastWidth = useRef<number | null>(null)
  const [menuOpen, setMenuOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)

  // 折几级靠量：容器多宽、内容多宽都是外部事实，所以 setState 只在 ResizeObserver 的回调里。
  // effect 不带依赖：每次重画后重新 observe，观察者下一帧再量一次，直到放得下或目录折完。
  // 容器宽度变了（窗口拉宽、窗格拉宽）就先全部放回来，再按需重折。
  useLayoutEffect(() => {
    const element = container.current
    if (element === null || directories.length === 0) return
    const observer = new ResizeObserver(() => {
      const width = element.clientWidth
      const resized = lastWidth.current !== width
      lastWidth.current = width
      if (resized) setHiddenCount(0)
      if (element.scrollWidth > element.clientWidth) {
        setHiddenCount((count) => (resized ? 1 : Math.min(count + 1, directories.length)))
      }
    })
    observer.observe(element)
    return () => observer.disconnect()
  })

  // 打开菜单时焦点落在第一项
  useEffect(() => {
    if (!menuOpen) return
    menu.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus()
  }, [menuOpen])

  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    const rows = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])
    const current = rows.indexOf(document.activeElement as HTMLButtonElement)
    if (event.key === 'Escape') {
      event.preventDefault()
      setMenuOpen(false)
      trigger.current?.focus()
      return
    }
    let next = -1
    if (event.key === 'ArrowDown') next = current + 1
    else if (event.key === 'ArrowUp') next = current - 1
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = rows.length - 1
    else return
    event.preventDefault()
    const row = rows[((next % rows.length) + rows.length) % rows.length]
    row?.focus()
  }

  const hidden = directories.slice(0, hiddenCount)
  const visible = directories.slice(hiddenCount)

  return (
    <nav
      ref={container}
      aria-label="文件路径"
      data-slot="breadcrumb"
      className="flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden"
    >
      {folder !== null && (
        <>
          <BreadcrumbSegmentMenu
            trigger={
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => revealFolder(folder, folder)}
                className="h-5 min-w-0 shrink-0 rounded-sm px-1 text-xs font-normal text-muted-foreground"
              >
                <span className="max-w-32 truncate">{fileBaseName(folder)}</span>
              </Button>
            }
            absolutePath={folder}
            relativePath={null}
          />
          <Chevron />
        </>
      )}
      {hiddenCount > 0 && (
        <>
          <Popover open={menuOpen} onOpenChange={setMenuOpen}>
            <PopoverTrigger
              ref={trigger}
              type="button"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              aria-label={`被折叠的文件夹（${hidden.length}）`}
              className="flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/30 aria-expanded:bg-accent aria-expanded:text-foreground"
            >
              <MoreHorizontal className="size-3.5" aria-hidden="true" />
            </PopoverTrigger>
            <PopoverContent
              align="start"
              side="bottom"
              sideOffset={4}
              className="w-56 gap-0 rounded-md bg-surface-raised p-1 shadow-md"
            >
              <div ref={menu} role="menu" aria-label="被折叠的文件夹" onKeyDown={onMenuKeyDown}>
                {hidden.map((directory, index) => {
                  const absolute = joinSegments(folder ?? '', directories.slice(0, index + 1))
                  return (
                    <button
                      key={absolute}
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setMenuOpen(false)
                        revealFolder(folder, absolute)
                      }}
                      className="flex h-7 w-full items-center gap-2 rounded-sm px-2 text-left text-xs outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:bg-accent focus-visible:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <span className="min-w-0 flex-1 truncate">{directory}</span>
                    </button>
                  )
                })}
              </div>
            </PopoverContent>
          </Popover>
          <Chevron />
        </>
      )}
      {visible.map((directory, index) => {
        const absolute =
          folder === null ? null : joinSegments(folder, directories.slice(0, hiddenCount + index + 1))
        return (
          <Fragment key={absolute ?? directory}>
            <BreadcrumbSegmentMenu
              trigger={
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  onClick={() => {
                    if (absolute !== null) revealFolder(folder, absolute)
                  }}
                  className="h-5 min-w-0 shrink-0 rounded-sm px-1 text-xs font-normal text-muted-foreground"
                >
                  <span className="max-w-32 truncate">{directory}</span>
                </Button>
              }
              absolutePath={absolute ?? directory}
              relativePath={directories.slice(0, hiddenCount + index + 1).join('/')}
            />
            <Chevron />
          </Fragment>
        )
      })}
      <BreadcrumbSegmentMenu
        trigger={
          <span
            tabIndex={-1}
            className="min-w-0 shrink truncate px-1 font-medium text-foreground outline-none"
            aria-current="page"
          >
            {file}
          </span>
        }
        absolutePath={filePath}
        relativePath={segments === null ? null : segments.join('/')}
      />
    </nav>
  )
}

function Chevron() {
  return <ChevronRight className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
}
