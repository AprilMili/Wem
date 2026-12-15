/**
 * FileTree — 工作台侧边栏「文件」视图：这个工作台（= 一个文件夹）的文件树
 *
 * 数据全部走 daemon 的 fs.list（按文件夹，一层一层拉，展开才拉）：渲染进程不碰
 * 本地文件系统，也不需要先有会话。daemon 一页最多 500 条，后面还有就给 has_more——
 * 这里如实写「还有更多」，不把半个目录当成整个目录。
 *
 * 要换一个工作台用侧边栏顶上的切换器；这里顶上的按钮是再打开一个文件夹成一个工作台（lib/pickFolderToOpen）。
 * 点文件按扩展名分派（lib/openPathTab）：笔记进编辑器，其余都进代码预览——
 * 二进制、超大文件由预览自己判，给只读说明与「用系统应用打开」的按钮，不自动跳出去。
 */

import { useEffect, useState, type ReactNode } from 'react'
import { ChevronRight, File, Folder, FolderOpen, FolderTree } from 'lucide-react'
import { listDir } from '@/api/fs'
import type { DirectoryListing } from '@/api/fs'
import { isElectron } from '@/api/fs'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import { openPathAsTab } from '@/lib/openPathTab'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useWindowStore } from '@/layout/windowStore'

/** 这一页之后还有条目：说清一页多大 */
function MoreHint() {
  return (
    <p className="px-2 py-1 text-xs text-amber-600">
      还有更多（每页 500 条）
    </p>
  )
}

function TreeNode({
  folder,
  entry,
  depth,
}: {
  folder: string
  entry: DirectoryListing['entries'][number]
  depth: number
}) {
  const [expanded, setExpanded] = useState(false)
  const [listing, setListing] = useState<DirectoryListing | null>(null)
  const [error, setError] = useState<string | null>(null)
  const isActive = useWindowStore((s) => s.panes.tabs[entry.path] !== undefined)

  const toggle = async (): Promise<void> => {
    if (!entry.is_directory) {
      await openPathAsTab(entry.path)
      return
    }
    if (!expanded && listing === null) {
      try {
        setListing(await listDir(folder, entry.path))
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause))
      }
    }
    setExpanded(!expanded)
  }

  const Icon = entry.is_directory ? (expanded ? FolderOpen : Folder) : File
  const size =
    entry.size_bytes === null || entry.size_bytes === undefined
      ? ''
      : ` · ${Math.max(1, Math.round(Number(entry.size_bytes) / 1024))} KB`

  return (
    <div>
      <div
        className={`group flex items-center rounded-md text-sm transition-colors ${
          isActive ? 'bg-accent/60 text-foreground' : 'hover:bg-accent/30 text-foreground'
        }`}
        style={{ paddingLeft: `${depth * 14 + 8}px`, paddingRight: '4px' }}
      >
        <span className="w-5 shrink-0 flex items-center justify-center text-muted-foreground">
          {entry.is_directory && (
            <ChevronRight className={`h-3 w-3 transition-transform ${expanded ? 'rotate-90' : ''}`} />
          )}
        </span>
        <Icon className="mr-2 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        <button
          onClick={() => void toggle()}
          className="flex-1 truncate py-2 text-left cursor-pointer"
          title={`${entry.path}${size}`}
        >
          {entry.name}
        </button>
      </div>
      {expanded && (
        <div>
          {error !== null && <p className="px-2 py-1 text-xs text-destructive">读不出来：{error}</p>}
          {listing !== null && listing.entries.length === 0 && (
            <p className="px-2 py-1 text-xs text-muted-foreground">空目录</p>
          )}
          {listing !== null &&
            listing.entries.map((child) => (
              <TreeNode
                key={child.path}
                folder={folder}
                entry={child}
                depth={depth + 1}
              />
            ))}
          {listing !== null && listing.has_more && <MoreHint />}
        </div>
      )}
    </div>
  )
}

export function FileTree() {
  const folder = useFolderStore((s) => s.dir)
  const openError = useWorkspaceStore((s) => s.error)
  const [listing, setListing] = useState<DirectoryListing | null>(null)
  const [error, setError] = useState<string | null>(null)
  /** 改一下就让 effect 重跑：列目录失败后的「重试」 */
  const [attempt, setAttempt] = useState(0)

  // 换文件夹：旧树作废（渲染期重置，不产生级联渲染）
  const [loadedFor, setLoadedFor] = useState<string | null>(null)
  if (loadedFor !== folder) {
    setLoadedFor(folder)
    setListing(null)
    setError(null)
  }

  useEffect(() => {
    if (folder === null) return
    let cancelled = false
    listDir(folder, '')
      .then((next) => {
        if (!cancelled) setListing(next)
      })
      .catch((cause: unknown) => {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause))
      })
    return () => {
      cancelled = true
    }
  }, [folder, attempt])

  let body: ReactNode
  if (folder === null) {
    body = (
      <EmptyState
        icon={FolderTree}
        title="还没有工作台"
        hint="打开一个文件夹，它的文件树从这里长出来。"
        action={
          isElectron() ? (
            <Button size="sm" onClick={() => void pickFolderToOpen()}>
              <FolderOpen /> 打开文件夹…
            </Button>
          ) : undefined
        }
      />
    )
  } else if (error !== null) {
    body = (
      <EmptyState
        icon={FolderTree}
        title="列不出这个文件夹"
        hint={error}
        action={
          <Button
            size="sm"
            onClick={() => {
              // 先把上次的失败清掉：骨架屏顶上，再让 effect 重跑
              setError(null)
              setListing(null)
              setAttempt((value) => value + 1)
            }}
          >
            重试
          </Button>
        }
      />
    )
  } else if (listing === null) {
    body = <SkeletonList rows={6} />
  } else {
    body = (
      <>
        {listing.entries.map((entry) => (
          <TreeNode key={entry.path} folder={folder} entry={entry} depth={0} />
        ))}
        {listing.has_more && <MoreHint />}
        {listing.entries.length === 0 && <EmptyState icon={Folder} title="空目录" />}
      </>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {isElectron() && (
        <Button variant="ghost" size="sm" className="m-2 self-start" onClick={() => void pickFolderToOpen()}>
          <FolderOpen /> {folder === null ? '打开文件夹…' : '打开其他文件夹…'}
        </Button>
      )}
      {openError !== null && <p className="px-2 pb-1 text-xs text-destructive">{openError}</p>}
      {body}
    </div>
  )
}
