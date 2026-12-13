/**
 * SessionsPanel — 当前文件夹的会话清单（导航标签）
 *
 * 点一条切会话；新建走同一处。会话列表本身来自 agentStore（daemon 的 sessions.list）。
 */

import { FolderPlus, History, Plus } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { pickFolderToOpen } from '@/components/layout/WorkspaceSwitcher'

export function SessionsPanel() {
  const sessions = useAgentStore((s) => s.sessions)
  const currentId = useAgentStore((s) => s.ctx.sessionId)
  const switchSession = useAgentStore((s) => s.switchSession)
  const newSession = useAgentStore((s) => s.newSession)

  return (
    <div className="p-2">
      <div className="mb-1 flex items-center gap-2 px-1">
        <span className="flex-1 text-xs text-muted-foreground">这个文件夹的会话</span>
        <button
          onClick={() => void pickFolderToOpen()}
          title="打开文件夹"
          className="flex items-center gap-1 rounded px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
        >
          <FolderPlus className="h-3 w-3" /> 打开文件夹
        </button>
        <button
          onClick={() => void newSession()}
          title="新建会话"
          className="flex items-center gap-1 rounded px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
        >
          <Plus className="h-3 w-3" /> 新建
        </button>
      </div>
      {sessions.length === 0 ? (
        <p className="px-2 py-2 text-xs text-muted-foreground">还没有会话：发第一句话就会建一条。</p>
      ) : (
        <ul>
          {sessions.map((session) => (
            <li key={session.id}>
              <button
                onClick={() => void switchSession(session.id)}
                title={session.id}
                className={`flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm cursor-pointer ${
                  session.id === currentId ? 'bg-accent/60 text-foreground' : 'text-muted-foreground hover:bg-accent/30'
                }`}
              >
                <History className="h-3.5 w-3.5 shrink-0" />
                <span className="min-w-0 flex-1 truncate">{session.title || '未命名'}</span>
                <span className="shrink-0 text-[10px]">{session.message_count} 条</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}