/**
 * FileTree — 工作台侧边栏「文件」视图：这个工作台（= 一个文件夹）的文件树
 *
 * 数据全部走 daemon 的 fs.list（按文件夹，一层一层拉，展开才拉）：渲染进程不碰
 * 本地文件系统，也不需要先有会话。daemon 一页最多 500 条，后面还有就给 has_more——
 * 这里如实写「还有更多」，不把半个目录当成整个目录。
 *
 * stale-while-revalidate：目录列表上一次的结果按文件夹缓存在 localStorage（listCache），
 * 挂载/换文件夹时先用缓存立刻画（超过 TTL 的淡着显示，表示在刷新），后台 fs.list 回来静默替换。
 * 连上 WS 之前发出的请求会被拒，所以每次连接打开（wsClient.onOpen）都补拉一遍。
 * 骨架屏只在 150ms 还没数据时才出现，不会闪一下骨架再闪一下内容。
 * 展开过的目录与滚动位置记在模块级的表里：刷新/切视图回来还在。
 *
 * 要换一个工作台用侧边栏顶上的选择器；这里顶上的按钮是再打开一个文件夹成一个工作台（lib/pickFolderToOpen）。
 * 点文件按扩展名分派（openPathTab.ts）：笔记进编辑器，其余文本都进代码预览。
 * 二进制文件置灰、点了不开标签只给一句说明——打不开就说打不开，不交给别的程序；
 * 超大文件进了预览由它自己判，只读 + 一句说明。
 */

import { useEffect, useRef, useState, type ReactNode } from 'react'
import { ChevronRight, File, Folder, FolderOpen, FolderTree } from 'lucide-react'
import { listDir } from '@/api/fs'
import type { DirectoryListingView } from '@/api/fs'
import { isElectron } from '@/api/fs'
import { isBinaryPath } from '@/api/fileKind'
import { CACHE_KEYS, isStale, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import { FILE_DRAG_TYPE } from '@/lib/dragTypes'
import { openPathAsTab } from './openPathTab'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useWindowStore } from '@/layout/windowStore'

/** 点了打不开的文件后那句说明停留的时间：够看清，不赖着 */
const NOTICE_MS = 4000

/** 展开过的目录（按文件夹分）：卸载/刷新后在本次会话里还记得 */
const expandedByFolder = new Map<string, Set<string>>()
/** 每个文件夹的滚动位置 */
const scrollByFolder = new Map<string, number>()

function expandedSet(folder: string): Set<string> {
  let set = expandedByFolder.get(folder)
  if (set === undefined) {
    set = new Set()
    expandedByFolder.set(folder, set)
  }
  return set
}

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
  onUnsupported,
}: {
  folder: string
  entry: DirectoryListingView['entries'][number]
  depth: number
  /** 点了打不开的文件：交一句说明给树顶 */
  onUnsupported(name: string): void
}) {
  const [expanded, setExpanded] = useState(() => expandedSet(folder).has(entry.path))
  const [listing, setListing] = useState<DirectoryListingView | null>(null)
  const [listingAt, setListingAt] = useState<number | null>(null)
  const [error, setError] = useState<string | null>(null)
  const isActive = useWindowStore((s) => s.panes.tabs[entry.path] !== undefined)
  const binary = !entry.is_directory && isBinaryPath(entry.path)
  const key = CACHE_KEYS.dir(folder, entry.path)
  const showSkeleton = useDelayed(expanded && listing === null && error === null)
  const stale = listingAt !== null && isStale(listingAt)

  /** 拉子目录：先读缓存立刻画，再 fs.list 替换；失败时只在这个目录没东西可看时报错 */
  const load = async (fromCache: boolean): Promise<void> => {
    if (fromCache && listing === null) {
      const cached = listCache.read<DirectoryListingView>(key)
      if (cached !== null) {
        setListing(cached.value)
        setListingAt(cached.at)
      }
    }
    try {
      const next = await listDir(folder, entry.path)
      const at = Date.now()
      setListing(next)
      setListingAt(at)
      setError(null)
      listCache.write(key, next, at)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  const toggle = async (): Promise<void> => {
    if (!entry.is_directory) {
      if (!(await openPathAsTab(entry.path))) onUnsupported(entry.name)
      return
    }
    const next = !expanded
    const set = expandedSet(folder)
    if (next) set.add(entry.path)
    else set.delete(entry.path)
    setExpanded(next)
    if (next) void load(true)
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
          isActive
            ? 'bg-accent/60 text-foreground'
            : binary
              ? 'text-muted-foreground/60'
              : 'hover:bg-accent/30 text-foreground'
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
          draggable={!entry.is_directory}
          onDragStart={(event) => {
            // 拖到文档树的文件夹上就收录进知识库；值只带路径，拖拽规则由接的那头定
            event.dataTransfer.setData(FILE_DRAG_TYPE, entry.path)
            event.dataTransfer.effectAllowed = 'copy'
          }}
          className={`flex-1 truncate py-2 text-left ${binary ? 'cursor-default' : 'cursor-pointer'}`}
          title={binary ? `二进制文件，暂不支持预览：${entry.path}` : `${entry.path}${size}`}
          aria-disabled={binary}
        >
          {entry.name}
        </button>
      </div>
      {expanded && (
        <div className={stale ? 'opacity-60' : undefined}>
          {error !== null && listing === null && <p className="px-2 py-1 text-xs text-destructive">读不出来：{error}</p>}
          {showSkeleton && <SkeletonList rows={3} className="p-2" />}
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
                onUnsupported={onUnsupported}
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
  const [listing, setListing] = useState<DirectoryListingView | null>(null)
  /** 这份 listing 是什么时候拿到的（缓存命中时是写入缓存那刻；null = 没有数据） */
  const [listingAt, setListingAt] = useState<number | null>(null)
  const [error, setError] = useState<string | null>(null)
  /** 改一下就让 effect 重跑：列目录失败后的「重试」 */
  const [attempt, setAttempt] = useState(0)
  /** 点了打不开的文件：树顶给一句说明，几秒后自己退 */
  const [notice, setNotice] = useState<string | null>(null)
  const scrollRef = useRef<HTMLDivElement>(null)
  /** 滚动位置要读最新值的事件回调里用 */
  const folderRef = useRef(folder)
  folderRef.current = folder

  useEffect(() => {
    if (notice === null) return
    const timer = setTimeout(() => setNotice(null), NOTICE_MS)
    return () => clearTimeout(timer)
  }, [notice])

  // 换文件夹：旧树作废，先拿这个文件夹的缓存顶上去（渲染期重置，不产生级联渲染）
  const [loadedFor, setLoadedFor] = useState<string | null>(null)
  if (loadedFor !== folder) {
    setLoadedFor(folder)
    const cached =
      folder === null ? null : listCache.read<DirectoryListingView>(CACHE_KEYS.dir(folder, ''))
    setListing(cached?.value ?? null)
    setListingAt(cached?.at ?? null)
    setError(null)
  }

  useEffect(() => {
    if (folder === null) return
    let cancelled = false
    const key = CACHE_KEYS.dir(folder, '')
    const load = (): void => {
      listDir(folder, '')
        .then((next) => {
          if (cancelled) return
          const at = Date.now()
          setListing(next)
          setListingAt(at)
          setError(null)
          listCache.write(key, next, at)
        })
        .catch((cause: unknown) => {
          if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause))
        })
    }
    load()
    // 连上之前发出的会被拒：每次连上都补拉一遍
    const off = wsClient.onOpen(load)
    return () => {
      cancelled = true
      off()
    }
  }, [folder, attempt])

  // 换文件夹或数据到了：恢复这个文件夹上次的滚动位置
  useEffect(() => {
    const element = scrollRef.current
    if (element === null || folder === null) return
    element.scrollTop = scrollByFolder.get(folder) ?? 0
  }, [folder, listing])

  const loading = folder !== null && listing === null && error === null
  const showSkeleton = useDelayed(loading)
  const stale = listingAt !== null && isStale(listingAt)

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
  } else if (error !== null && listing === null) {
    body = (
      <EmptyState
        icon={FolderTree}
        title="列不出这个文件夹"
        hint={error}
        action={
          <Button
            size="sm"
            onClick={() => {
              // 先把上次的失败清掉：等 effect 重跑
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
    // 快的时候什么都不画（不闪骨架）；慢了才淡入骨架
    body = showSkeleton ? <SkeletonList rows={6} /> : null
  } else {
    body = (
      <>
        {error !== null && (
          <p className="px-2 pb-1 text-xs text-destructive" title={error}>
            刷新失败：{error}
          </p>
        )}
        <div className={stale ? 'opacity-60' : undefined} title={stale ? '这是缓存的旧目录，正在刷新' : undefined}>
          {listing.entries.map((entry) => (
            <TreeNode key={entry.path} folder={folder} entry={entry} depth={0} onUnsupported={setNotice} />
          ))}
          {listing.has_more && <MoreHint />}
          {listing.entries.length === 0 && <EmptyState icon={Folder} title="空目录" />}
        </div>
      </>
    )
  }

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col">
      {isElectron() && (
        <Button variant="ghost" size="sm" className="m-2 self-start" onClick={() => void pickFolderToOpen()}>
          <FolderOpen /> {folder === null ? '打开文件夹…' : '打开其他文件夹…'}
        </Button>
      )}
      {openError !== null && <p className="px-2 pb-1 text-xs text-destructive">{openError}</p>}
      {notice !== null && <p className="px-2 pb-1 text-xs text-muted-foreground">二进制文件，暂不支持预览：{notice}</p>}
      {/* 树自己的滚动容器：滚动位置按文件夹记着，切走再回来还在 */}
      <div
        ref={scrollRef}
        className="min-h-0 flex-1 overflow-y-auto"
        onScroll={(event) => {
          const current = folderRef.current
          if (current !== null) scrollByFolder.set(current, event.currentTarget.scrollTop)
        }}
      >
        {body}
      </div>
    </div>
  )
}
