/**
 * 会话列表的右键菜单内容：一行上的动作，以及列表空白处的新建对话
 *
 * 没有 RPC 的项不画：重命名、导出 Markdown（`sessions.*` 里没有这两个方法），记在
 * docs/06-clients/desktop/01-总览.md 的待办里。删除走 agentStore.destroySession（会话与它的标签一起收掉）。
 */

import { Copy, MessageSquare, Trash2 } from 'lucide-react'
import type { SessionSummary } from '@/api/generated/SessionSummary'
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from '@/components/ui/context-menu'
import { copyText } from '@/lib/clipboard'

export function SessionRowMenuContent({
  session,
  onDelete,
}: {
  session: SessionSummary
  onDelete(session: SessionSummary): void
}) {
  return (
    <ContextMenuContent className="w-48">
      <ContextMenuItem onClick={() => copyText(session.id)}>
        <Copy aria-hidden="true" />
        复制会话 ID
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem
        className="text-danger data-highlighted:bg-danger/10 data-highlighted:text-danger"
        onClick={() => onDelete(session)}
      >
        <Trash2 aria-hidden="true" />
        删除对话
      </ContextMenuItem>
    </ContextMenuContent>
  )
}

export function SessionListBlankMenuContent({ onNewChat }: { onNewChat(): void }) {
  return (
    <ContextMenuContent className="w-44">
      <ContextMenuItem onClick={onNewChat}>
        <MessageSquare aria-hidden="true" />
        新建对话
      </ContextMenuItem>
    </ContextMenuContent>
  )
}