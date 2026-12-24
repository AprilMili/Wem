/**
 * SessionList — 对话列表：只列 folder 这一个文件夹下的对话（个人空间列表给个人空间的路径，工作台列表给工作台选的文件夹）
 *
 * 两边不混靠的就是会话记着自己的文件夹。「新建对话」在侧栏头部（Sidebar）：+ 图标钮开一块空白对话，
 * 会话归当前文件夹，第一句话发出时才建（见 agentStore.send）；点一条切过去，标签开在焦点窗格。
 * 列表来自 agentStore.sessions（不含助手会话，全局一份）；挂载时拉一次全量，按当前文件夹过滤。
 */

import { useEffect } from 'react'
import { FolderOpen, MessagesSquare } from 'lucide-react'
import { isElectron } from '@/api/fs'
import type { SessionSummary } from '@/api/generated/SessionSummary'
import { isStale } from '@/api/listCache'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useAgentStore } from '@/stores/agentStore'
import { newChatIn, openSessionTab } from '@/lib/newChat'
import { useWindowStore } from '@/layout/windowStore'
import { useDelayed } from '@/hooks/useDelayed'
import { Button } from '@/components/ui/button'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import { SessionListBlankMenuContent, SessionRowMenuContent } from './sessionListContextMenu'

/** 切到已有会话的标签 */
function openSession(id: string): void {
  const session = useAgentStore.getState().sessions.find((candidate) => candidate.id === id)
  openSessionTab(session ?? { id, title: '' })
}

export function SessionList({ folder }: { folder: string | null }) {
  const sessions = useAgentStore((s) => s.sessions)
  /** 这份列表是什么时候拿到的：null = 还没拿到过（缓存也没有） */
  const sessionsAt = useAgentStore((s) => s.sessionsAt)
  const loading = sessionsAt === null
  const showSkeleton = useDelayed(loading)
  const stale = sessionsAt !== null && isStale(sessionsAt)
  // 开着的会话都标出来，当前激活的那个再重一档（一条会话一个标签，切标签就是切会话）
  const panes = useWindowStore((s) => s.panes)
  const openIds = new Set(Object.values(panes.tabs).map((tab) => tab.sessionId))
  const activeSessionId = useWindowStore((s) => {
    const node = s.panes.nodes[s.panes.activePaneId]
    if (node === undefined || !('activeTabId' in node) || node.activeTabId === null) return undefined
    return s.panes.tabs[node.activeTabId]?.sessionId
  })

  useEffect(() => {
    void useAgentStore.getState().init()
    void useAgentStore.getState().refreshSessions()
  }, [])

  if (folder === null) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
        <EmptyState
          icon={FolderOpen}
          title="还没有工作台"
          hint="打开一个文件夹，这里列出它的对话。"
          action={
            isElectron() ? (
              <Button size="sm" onClick={() => void pickFolderToOpen()}>
                <FolderOpen /> 打开文件夹…
              </Button>
            ) : undefined
          }
        />
      </div>
    )
  }

  const mine = sessions.filter((session) => session.folder === folder)
  const sorted = [...mine].sort((a, b) => b.updated_at.localeCompare(a.updated_at))

  /** 删除一条对话：不可撤销，先问一句；会话、它的标签与分片由 store 一起收掉 */
  const removeSession = (session: SessionSummary): void => {
    if (!window.confirm(`删除对话「${session.title || '未命名对话'}」？它的消息会一起删掉。`)) return
    void useAgentStore.getState().destroySession(session.id)
  }

  if (loading) {
    // 快的时候什么都不画（不闪骨架）；慢了才淡入骨架
    return <div className="flex min-h-0 flex-1 flex-col">{showSkeleton ? <SkeletonList rows={6} /> : null}</div>
  }

  return (
    <ContextMenu>
      {/* min-h-full：外层滚动容器是块布局（不是 flex），右栏「空白处」要算在这层上，点列表下面的空地才有新建对话 */}
      <ContextMenuTrigger render={<div className="flex min-h-full flex-1 flex-col p-2 outline-none" tabIndex={-1} />}>
        {sorted.length === 0 ? (
          <EmptyState icon={MessagesSquare} title="这里还没有对话" />
        ) : (
          <ul
            className={stale ? 'opacity-60' : undefined}
            title={stale ? '这是缓存的旧列表，正在刷新' : undefined}
          >
            {sorted.map((session) => (
              <li key={session.id}>
                <ContextMenu>
                  <ContextMenuTrigger
                    render={
                      <Button
                        variant="ghost"
                        onClick={() => openSession(session.id)}
                        className={`h-9 w-full justify-start gap-2 rounded-sm px-2 py-0 text-left text-sm ${
                          openIds.has(session.id)
                            ? `bg-accent text-foreground ${session.id === activeSessionId ? 'font-medium' : 'font-normal'}`
                            : 'font-normal text-muted-foreground'
                        }`}
                      />
                    }
                  >
                    <span className="min-w-0 flex-1 truncate">{session.title || '未命名对话'}</span>
                  </ContextMenuTrigger>
                  <SessionRowMenuContent session={session} onDelete={removeSession} />
                </ContextMenu>
              </li>
            ))}
          </ul>
        )}
      </ContextMenuTrigger>
      <SessionListBlankMenuContent onNewChat={() => newChatIn(folder)} />
    </ContextMenu>
  )
}
