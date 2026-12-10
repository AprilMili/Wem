/**
 * TopBar — 顶栏：会话切换 · 全局搜索 · daemon 状态
 *
 * 窗口拖拽区在它上面那行（FolderBar，Electron hiddenInset 标题栏），这里只放
 * 操作与状态。会话切换先做「显示当前会话 + 点它跳到对话标签」，完整的多会话
 * 切换器在文件夹对话的头部。
 */

import { Search, Sparkles } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { AGENT_TAB, useTabStore } from '@/stores/tabStore'
import { daemonStatusLabel, isDaemonProblem, useDaemonStatus } from '@/api/daemonStatus'

export function TopBar({ onOpenSearch }: { onOpenSearch(): void }) {
  const sessions = useAgentStore((s) => s.sessions)
  const sessionId = useAgentStore((s) => s.ctx.sessionId)
  const openTab = useTabStore((s) => s.openTab)
  const status = useDaemonStatus()

  const current = sessions.find((session) => session.id === sessionId)

  return (
    <div className="shrink-0 flex items-center gap-2 px-3 py-1 border-b border-border bg-background">
      <button
        onClick={() => openTab(AGENT_TAB)}
        title={sessionId ?? '还没有会话'}
        className="flex items-center gap-1.5 min-w-0 max-w-[45%] rounded px-1.5 py-0.5 text-xs text-foreground hover:bg-accent/40 cursor-pointer"
      >
        <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary" />
        <span className="truncate">{current?.title || '会话'}</span>
        {current && (
          <span className="shrink-0 text-[10px] text-muted-foreground">{current.message_count} 条</span>
        )}
      </button>

      <button
        onClick={onOpenSearch}
        title="全局搜索与命令面板（Ctrl+K）"
        className="flex items-center gap-1.5 rounded border border-border bg-background px-2 py-0.5 text-[11px] text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
      >
        <Search className="h-3 w-3" />
        搜索 / 命令
      </button>

      <div className="flex-1" />

      <span
        title={status?.kind === 'failed' ? status.logPath : undefined}
        className={`shrink-0 rounded-full px-2 py-0.5 text-[11px] ${
          isDaemonProblem(status)
            ? 'bg-destructive/10 text-destructive'
            : 'bg-muted/50 text-muted-foreground'
        }`}
      >
        {daemonStatusLabel(status)}
      </span>
    </div>
  )
}
