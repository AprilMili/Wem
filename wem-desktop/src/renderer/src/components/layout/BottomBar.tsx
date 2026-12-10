/**
 * BottomBar — 底栏：终端输出 · 系统提示 · 状态栏
 *
 * 系统面。终端输出还没有接（任务流排后面），所以这里给的是「没有输出」这种
 * 诚实空态，而不是假日志；系统提示用会话里的 lastNotice；状态栏放 daemon 状态
 * 与上下文用量。
 */

import { Terminal } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { daemonStatusLabel, isDaemonProblem, useDaemonStatus } from '@/api/daemonStatus'

export function BottomBar() {
  const notice = useAgentStore((s) => s.ctx.lastNotice)
  const usage = useAgentStore((s) => s.ctx.usage)
  const status = useDaemonStatus()

  return (
    <div className="shrink-0 flex items-center gap-3 px-3 py-1 border-t border-border bg-muted/30 text-[11px] text-muted-foreground">
      <span className="flex items-center gap-1 shrink-0">
        <Terminal className="h-3 w-3" />
        终端输出
        <span className="text-muted-foreground/60">（任务跑起来后显示在这里）</span>
      </span>

      <span className="flex-1 min-w-0 truncate" title={notice ?? undefined}>
        {notice ?? '系统提示'}
      </span>

      {usage && (
        <span className="shrink-0">
          上下文 {Math.round(usage.used / 1000)}k / {Math.round(usage.max / 1000)}k
        </span>
      )}
      <span className={`shrink-0 ${isDaemonProblem(status) ? 'text-destructive' : ''}`}>
        {daemonStatusLabel(status)}
      </span>
    </div>
  )
}
