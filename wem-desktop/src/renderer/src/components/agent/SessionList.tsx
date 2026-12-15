/**
 * SessionList — 对话列表：只列当前上下文这个文件夹下的对话（个人空间 = 它的数据路径，工作台 = 那个文件夹）
 *
 * 两边不混靠的就是会话记着自己的文件夹。顶上「新建对话」开一块空白对话，会话归当前文件夹，
 * 第一句话发出时才建（见 agentStore.send）；点一条切过去。两者都把会话标签开在当前激活的窗口。
 * 列表来自 agentStore.sessions（不含助手会话，全局一份）；挂载时拉一次全量，按当前文件夹过滤。
 */

import { useEffect } from 'react'
import { FolderOpen, Plus } from 'lucide-react'
import { isElectron } from '@/api/fs'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useAgentStore } from '@/stores/agentStore'
import { useFolderStore } from '@/stores/folderStore'
import { CHAT_TAB } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { Button } from '@/components/ui/button'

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
      <div className="p-2">
        <p className="px-1 py-2 text-xs text-muted-foreground">打开一个文件夹，这里列出它的对话</p>
        {isElectron() && (
          <Button variant="outline" size="sm" className="w-full" onClick={() => void pickFolderToOpen()}>
            <FolderOpen /> 打开文件夹…
          </Button>
        )}
      </div>
    )
  }

  const mine = sessions.filter((session) => session.folder === folder)
  const sorted = [...mine].sort((a, b) => b.updated_at.localeCompare(a.updated_at))

  return (
    <div className="p-2">
      <Button variant="outline" size="sm" className="mb-1 w-full" onClick={() => openChat(null)}>
        <Plus /> 新建对话
      </Button>
      {sorted.length === 0 ? (
        <p className="px-1 py-2 text-xs text-muted-foreground">这里还没有对话</p>
      ) : (
        <ul>
          {sorted.map((session) => (
            <li key={session.id}>
              <button
                onClick={() => openChat(session.id)}
                title={session.folder ?? session.id}
                className={`flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm cursor-pointer ${
                  session.id === currentId
                    ? 'bg-accent/60 text-foreground'
                    : 'text-muted-foreground hover:bg-accent/30'
                }`}
              >
                <span className="min-w-0 flex-1 truncate">{session.title || '未命名对话'}</span>
                <span className="shrink-0 text-[10px]">{session.message_count} 条</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}
