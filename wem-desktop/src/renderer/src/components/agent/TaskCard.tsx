/**
 * TaskCard — 会话流里的内联任务卡
 *
 * 任务不是面板：它出现在被发起的位置，顺读就看到。卡片本身只有一行（状态点 + 命令 +
 * 右侧状态/时长），点一下展开输出（限高 300、内部滚动、120ms 过渡），再点收起。
 *
 * 协议还没给时长与退出码，所以右侧只放状态词，不编数字。
 */

import { useState } from 'react'
import { ChevronDown } from 'lucide-react'
import type { RosterEntry } from '@/api/generated/RosterEntry'
import { taskActivity } from '@/api/taskStatus'
import { TaskOutput } from './TaskOutput'

/** 状态点：运行中琥珀 + 脉动、完成绿、失败红 */
function statusLook(status: string): { dot: string; label: string; pulse: boolean } {
  const normalized = status.toLowerCase()
  if (normalized.includes('fail') || normalized.includes('error') || normalized.includes('cancel')) {
    return { dot: 'bg-destructive', label: '失败', pulse: false }
  }
  if (taskActivity(status) === 'active') return { dot: 'bg-amber-500', label: '在跑', pulse: true }
  return { dot: 'bg-green-500', label: '完成', pulse: false }
}

export function TaskCard({ task }: { task: RosterEntry }) {
  const [expanded, setExpanded] = useState(false)
  /** 展开过一次就一直挂着：再展开不必从头重读输出 */
  const [mounted, setMounted] = useState(false)
  const [hasNew, setHasNew] = useState(false)
  const look = statusLook(task.status)

  const toggle = (): void => {
    if (!mounted) setMounted(true)
    setExpanded((current) => {
      if (!current) setHasNew(false)
      return !current
    })
  }


  return (
    <div
      data-task-id={task.id}
      className={`my-1 overflow-hidden rounded-md border border-border/70 transition-colors hover:border-border ${
        hasNew && !expanded ? 'border-l-2 border-l-primary' : ''
      }`}
    >
      <div className="flex items-center gap-2 px-2 py-1 text-[11px]">
        <button onClick={toggle} className="flex min-w-0 flex-1 items-center gap-2 text-left cursor-pointer">
          <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${look.dot} ${look.pulse ? 'animate-pulse' : ''}`} />
          <span className="min-w-0 truncate font-mono text-foreground/90">{task.summary || task.id}</span>
          <ChevronDown
            className={`h-3 w-3 shrink-0 text-muted-foreground transition-transform duration-[120ms] ${
              expanded ? 'rotate-180' : ''
            }`}
          />
        </button>
        <span className="shrink-0 text-muted-foreground" title={`状态取自 daemon 的登记状态列：${task.status || '（无状态）'}`}>
          {look.label}
        </span>
      </div>

      {/* 展开：高度 + 透明度一起过渡（120ms），限高 300、内部滚动 */}
      <div
        className={`overflow-hidden transition-[max-height,opacity] duration-[120ms] ease-out ${
          expanded ? 'max-h-[300px] opacity-100' : 'max-h-0 opacity-0'
        }`}
      >
        {mounted && (
          <div className="h-[300px] border-t border-border/60 bg-[#0d1117] text-[11px]">
            <TaskOutput task={task} onGrew={() => setHasNew(true)} />
          </div>
        )}
      </div>
    </div>
  )
}