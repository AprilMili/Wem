/**
 * SessionList — 对话列表：只列当前上下文这个文件夹下的对话（个人空间 = 它的数据路径，工作台 = 那个文件夹）
 *
 * 两边不混靠的就是会话记着自己的文件夹。顶上「新建对话」开一块空白对话，会话归当前文件夹，
 * 第一句话发出时才建（见 agentStore.send）；点一条切过去。两者都把会话标签开在焦点窗格。
 * 列表来自 agentStore.sessions（不含助手会话，全局一份）；挂载时拉一次全量，按当前文件夹过滤。
 */

import { useEffect } from 'react'
import { FolderOpen, MessagesSquare, Plus } from 'lucide-react'
import { isElectron } from '@/api/fs'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useAgentStore } from '@/stores/agentStore'
import { useFolderStore } from '@/stores/folderStore'
import { CHAT_TAB } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'

/** 开一块空白对话（id 为 null）或切到已有会话，并把会话标签开在当前激活的窗口 */
function openChat(id: string | null): void {
  const agent = useAgentStore.getState()
  if (id === null) void agent.newSession()
  else void agent.switchSession(id)
  useWindowStore.getState().openTab(CHAT_TAB)
}

export function SessionList() {
  const sessions = useAgentStore((s) => s.sessions)
  const currentId = useAgentStore((s) => s.ctx.sessionId)
  const folder = useFolderStore((s) => s.dir)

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

  return (
    <div className="flex min-h-0 flex-1 flex-col p-2">
      {sorted.length === 0 ? (
        <EmptyState
          icon={MessagesSquare}
          title="这里还没有对话"
          action={
            <Button size="sm" onClick={() => openChat(null)}>
              <Plus /> 新建对话
            </Button>
          }
        />
      ) : (
        <>
        <Button variant="outline" size="sm" className="mb-1 w-full" onClick={() => openChat(null)}>
          <Plus /> 新建对话
        </Button>
        <ul>
          {sorted.map((session) => (
            <li key={session.id}>
              <button
                onClick={() => openChat(session.id)}
                title={session.folder ?? session.id}
                className={`flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left text-sm transition-colors cursor-pointer ${
                  session.id === currentId
                    ? 'bg-accent text-foreground'
                    : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
                }`}
              >
                <span className="min-w-0 flex-1 truncate">{session.title || '未命名对话'}</span>
                <span className="shrink-0 text-xs">{session.message_count} 条</span>
              </button>
            </li>
          ))}
        </ul>
        </>
      )}
    </div>
  )
}
