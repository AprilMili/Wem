/**
 * BottomBar — 底栏：终端输出 · 系统提示 · 状态栏
 *
 * 系统面。终端输出接的是会话的后台任务流（TaskTerminal，只读）；系统提示用会话里的
 * lastNotice；状态栏放 daemon 状态与上下文用量。终端那块可以折叠，默认展开——
 * 空态里就写着「怎么产生任务」，藏起来就没意义。
 */

import { useState } from 'react'
import { ChevronDown, ChevronUp, Terminal } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { daemonStatusLabel, isDaemonProblem, useDaemonStatus } from '@/api/daemonStatus'
import { TaskTerminal } from './TaskTerminal'

export function BottomBar() {
  const notice = useAgentStore((s) => s.ctx.lastNotice)
  const usage = useAgentStore((s) => s.ctx.usage)
  const tasks = useAgentStore((s) => s.tasks)
  const status = useDaemonStatus()
  const [terminalOpen, setTerminalOpen] = useState(true)

  return (
    <div className="shrink-0 border-t border-border bg-muted/30">
      {terminalOpen && <TaskTerminal />}

      <div className="flex items-center gap-3 px-3 py-1 text-[11px] text-muted-foreground">
        <button
          onClick={() => setTerminalOpen((open) => !open)}
          className="flex shrink-0 items-center gap-1 rounded px-1 py-0.5 hover:bg-accent/40 hover:text-foreground cursor-pointer"
          title={terminalOpen ? '收起终端输出' : '展开终端输出'}
        >
          <Terminal className="h-3 w-3" />
          终端输出
          {tasks.length > 0 && <span className="text-muted-foreground/70">· {tasks.length} 个任务</span>}
          {terminalOpen ? <ChevronDown className="h-3 w-3" /> : <ChevronUp className="h-3 w-3" />}
        </button>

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
    </div>
  )
}
