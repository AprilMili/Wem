/**
 * TasksPanel — 会话的后台任务清单（右栏「任务」标签）
 *
 * 只列清单：id、命令摘要、状态字串。输出与轮询在底栏终端那条线（TaskTerminal）上，
 * 这里不重复拉。
 */

import { taskActivity } from '@/api/taskStatus'
import { useAgentStore } from '@/stores/agentStore'

export function TasksPanel() {
  const tasks = useAgentStore((s) => s.tasks)

  if (tasks.length === 0) {
    return (
      <p className="px-3 py-4 text-center text-xs text-muted-foreground">
        这个会话还没有后台任务。
        <br />
        让 agent 跑一个长时间命令（例如 `shell_exec` 带 run_in_background）就会出现在这里。
      </p>
    )
  }

  return (
    <ul className="py-1 text-[11px]">
      {tasks.map((task) => {
        const running = taskActivity(task.status) === 'active'
        return (
          <li key={task.id} className="flex items-center gap-1.5 px-2 py-1" title={`${task.id} · ${task.status}`}>
            <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${running ? 'bg-yellow-500' : 'bg-muted-foreground/50'}`} />
            <span className="min-w-0 flex-1 truncate font-mono text-foreground">{task.summary || task.id}</span>
            <span className="shrink-0 text-[10px] text-muted-foreground">{task.status || '（未给状态）'}</span>
          </li>
        )
      })}
      <li className="px-2 py-1 text-[10px] text-muted-foreground/70">
        状态取自 daemon 的登记状态列；运行时长与退出码协议暂未提供
      </li>
    </ul>
  )
}