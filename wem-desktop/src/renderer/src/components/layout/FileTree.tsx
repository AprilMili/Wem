/**
 * FileTree — 文件夹面板（工作目录树）
 *
 * 数据全部走 daemon 的 fs.list（会话作用域，一层一层拉，展开才拉）：渲染进程不碰
 * 本地文件系统。daemon 单层有上限，超了会给 truncated——这里如实写「还有更多」，
 * 不把半个目录当成整个目录。
 *
 * 点文件按扩展名分派（lib/openPathTab）：笔记进编辑器、代码进预览、其余交系统。
 */

import { useEffect, useState } from 'react'
import { ChevronRight, File, Folder, FolderOpen, MessagesSquare, NotebookPen } from 'lucide-react'
import { listDir } from '@/api/fs'
import type { DirectoryListing } from '@/api/fs'
import { fileKind } from '@/api/fileKind'
import { openPathAsTab } from '@/lib/openPathTab'
import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useTabStore, AGENT_TAB } from '@/stores/tabStore'
import { useAgentStore } from '@/stores/agentStore'

const HINT = 'px-3 py-2 text-xs text-muted-foreground'

/** 只看笔记时：目录都留，文件只留 .wemd */
function visibleEntries(listing: DirectoryListing, notesOnly: boolean) {
  return notesOnly
    ? listing.entries.filter((entry) => entry.is_directory || fileKind(entry.path) === 'note')
    : listing.entries
}

/** 目录里「被截断」的那句话：说清上限在哪、现在能做什么 */
function TruncatedHint() {
  return (
    <p className="px-2 py-1 text-[10px] text-amber-600">
      还有更多：这一层超过 daemon 的单层上限（500 条），只显示了前面的部分
    </p>
  )
}

function TreeNode({
  sessionId,
  entry,
  depth,
  notesOnly,
  workspace,
}: {
  sessionId: string
  entry: DirectoryListing['entries'][number]
  depth: number
  notesOnly: boolean
  workspace: string | null
}) {
  const [expanded, setExpanded] = useState(false)
  const [listing, setListing] = useState<DirectoryListing | null>(null)
  const [error, setError] = useState<string | null>(null)
  const isActive = useTabStore((s) => {
    const group = s.groups.find((candidate) => candidate.id === s.activeGroupId)
    const tab = group?.tabs.find((candidate) => candidate.id === group.activeTabId)
    return tab?.type === 'file' && tab.filePath === entry.path
  })

  const toggle = async (): Promise<void> => {
    if (!entry.is_directory) {
      await openPathAsTab(entry.path, workspace)
      return
    }
    if (!expanded && listing === null) {
      try {
        setListing(await listDir(sessionId, entry.path))
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause))
      }
    }
    setExpanded(!expanded)
  }

  const Icon = entry.is_directory ? (expanded ? FolderOpen : Folder) : File
  const size =
    entry.size_bytes === null ? '' : ` · ${Math.max(1, Math.round(Number(entry.size_bytes) / 1024))} KB`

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
        <Icon className="mr-1.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        <button
          onClick={() => void toggle()}
          className="flex-1 truncate py-1.5 text-left cursor-pointer"
          title={`${entry.path}${size}`}
        >
          {entry.name}
        </button>
      </div>
      {expanded && (
        <div>
          {error !== null && <p className="px-2 py-1 text-[10px] text-destructive">读不出来：{error}</p>}
          {listing !== null && listing.entries.length === 0 && (
            <p className="px-2 py-1 text-[10px] text-muted-foreground">空目录</p>
          )}
          {listing !== null &&
            visibleEntries(listing, notesOnly).map((child) => (
              <TreeNode
                key={child.path}
                sessionId={sessionId}
                entry={child}
                depth={depth + 1}
                notesOnly={notesOnly}
                workspace={workspace}
              />
            ))}
          {listing !== null && listing.truncated && <TruncatedHint />}
        </div>
      )}
    </div>
  )
}

export function FileTree() {
  const sessionId = useAgentStore((s) => s.ctx.sessionId)
  const dir = useFolderStore((s) => s.dir)
  const workspace = useWorkspaceStore((s) => s.current)
  const [notesOnly, setNotesOnly] = useState(false)
  const [listing, setListing] = useState<DirectoryListing | null>(null)
  const [error, setError] = useState<string | null>(null)

  // 换会话或换目录：旧树作废（渲染期重置，不产生级联渲染）
  const [loadedFor, setLoadedFor] = useState<string | null>(null)
  if (loadedFor !== sessionId) {
    setLoadedFor(sessionId)
    setListing(null)
    setError(null)
  }

  useEffect(() => {
    if (sessionId === null) return
    let cancelled = false
    listDir(sessionId, '')
      .then((next) => {
        if (!cancelled) setListing(next)
      })
      .catch((cause: unknown) => {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause))
      })
    return () => {
      cancelled = true
    }
  }, [sessionId])

  return (
    <div className="p-2">
      <div className="mb-1 flex items-center gap-2 px-1">
        {/* 文件夹对话入口：恢复本文件夹会话并打开对话标签（与助手标签分开） */}
        <button
          onClick={() => {
            void useAgentStore.getState().ensureFolder()
            useTabStore.getState().openTab(AGENT_TAB)
          }}
          className="flex flex-1 items-center gap-1.5 rounded px-1.5 py-1 text-xs text-foreground hover:bg-accent/40 cursor-pointer"
          title={dir ?? undefined}
        >
          <MessagesSquare className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          文件夹对话
        </button>
        <button
          onClick={() => setNotesOnly((current) => !current)}
          className={`flex items-center gap-1 rounded px-1.5 py-1 text-[11px] cursor-pointer ${
            notesOnly ? 'bg-primary/10 text-primary' : 'text-muted-foreground hover:bg-accent/40'
          }`}
          title="只看 .wemd 笔记"
        >
          <NotebookPen className="h-3 w-3" /> 只看笔记
        </button>
      </div>

      {sessionId === null ? (
        <p className={HINT}>文件属于会话的工作目录：先在上方开一个文件夹对话</p>
      ) : error !== null ? (
        <p className={`${HINT} text-destructive`}>列目录失败：{error}</p>
      ) : listing === null ? (
        <p className={HINT}>加载中…</p>
      ) : (
        <>
          {visibleEntries(listing, notesOnly).map((entry) => (
            <TreeNode
              key={entry.path}
              sessionId={sessionId}
              entry={entry}
              depth={0}
              notesOnly={notesOnly}
              workspace={workspace}
            />
          ))}
          {listing.truncated && <TruncatedHint />}
          {listing.entries.length === 0 && <p className={HINT}>这个目录是空的</p>}
        </>
      )}
    </div>
  )
}
