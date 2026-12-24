/**
 * TaskCard — 会话流里的内联任务卡
 *
 * 任务不是面板：它出现在被发起的位置，顺读就看到。卡片本身只有一行（状态点 + 命令 +
 * 右侧状态 · 耗时 · 退出码），点一下展开输出（限高 300、内部滚动、120ms 过渡），再点收起。
 *
 * 状态、耗时、退出码全部来自协议的任务行（RosterEntry：status / started_at / finished_at / exit_code）：
 * status 是枚举，按它分支；耗时由两个时间戳相减，渲染端不量时间。
 */

import { useState } from 'react'
import { ChevronDown } from 'lucide-react'
import type { RosterEntryView } from '@/api/generated/RosterEntryView'
import type { RosterStatus } from '@/api/generated/RosterStatus'
import { Button } from '@/components/ui/button'
import { TaskOutput } from './TaskOutput'

/**
 * 状态 → 状态点与文字：点用状态色，压着对比度，不抢正文。
 * 枚举是执行单元共用的（agent 行也在用）；任务行只会落在下面五档，其余给中性样式
 */
function statusLook(status: RosterStatus): { dot: string; label: string; pulse: boolean } {
  switch (status) {
    case 'running':
      return { dot: 'bg-warning', label: '在跑', pulse: true }
    case 'done':
      return { dot: 'bg-success', label: '完成', pulse: false }
    case 'failed':
      return { dot: 'bg-danger', label: '失败', pulse: false }
    case 'cancelled':
      return { dot: 'bg-muted-foreground', label: '已取消', pulse: false }
    case 'timed_out':
      return { dot: 'bg-warning', label: '超时', pulse: false }
    default:
      return { dot: 'bg-muted-foreground', label: '', pulse: false }
  }
}

/** 耗时：两个 RFC3339 时间戳相减；缺一个或解析不了就不显示（不编数字） */
function durationOf(task: RosterEntryView): string | null {
  if (task.started_at === null || task.finished_at === null) return null
  const ms = Date.parse(task.finished_at) - Date.parse(task.started_at)
  if (!Number.isFinite(ms) || ms < 0) return null
  if (ms < 1000) return `${ms}ms`
  const s = ms / 1000
  if (s < 60) return `${s.toFixed(1)}s`
  const whole = Math.round(s)
  return `${Math.floor(whole / 60)} 分 ${whole % 60} 秒`
}

export function TaskCard({
  task,
  sessionId,
}: {
  task: RosterEntryView
  sessionId: string | null
}) {
  const [expanded, setExpanded] = useState(false)
  /** 展开过一次就一直挂着：再展开不必从头重读输出 */
  const [mounted, setMounted] = useState(false)
  const [hasNew, setHasNew] = useState(false)
  const look = statusLook(task.status)
  const duration = durationOf(task)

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
      className={`my-1 overflow-hidden rounded-md bg-muted/40 transition-colors hover:bg-muted/60 ${
        hasNew && !expanded ? 'border-l-2 border-l-primary' : ''
      }`}
    >
      <div className="flex items-center gap-2 px-2 py-1 text-xs">
        <Button
          variant="ghost"
          size="xs"
          onClick={toggle}
          className="h-auto min-w-0 flex-1 justify-start gap-2 px-0 py-0 text-left text-xs font-normal"
        >
          {look.label !== '' && (
            <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${look.dot} ${look.pulse ? 'animate-pulse' : ''}`} />
          )}
          <span className="min-w-0 truncate font-mono text-foreground">{task.summary || task.id}</span>
          <ChevronDown
            className={`h-3 w-3 shrink-0 text-muted-foreground transition-transform ${
              expanded ? 'rotate-180' : ''
            }`}
          />
        </Button>
        <span
          className="flex shrink-0 items-center gap-2 text-muted-foreground tabular-nums"
          title={`状态取自 daemon 的任务行（${task.status}）`}
        >
          {duration !== null && <span>{duration}</span>}
          {task.exit_code !== null && <span>退出码 {task.exit_code}</span>}
          {look.label !== '' && <span>{look.label}</span>}
        </span>
      </div>

      {/* 展开：高度 + 透明度一起过渡（120ms），限高 300、内部滚动。
          输出区用内容底色（不是写死的终端黑）：浅色主题下深底配深字读不了 */}
      <div
        className={`overflow-hidden transition-[max-height,opacity] ${
          expanded ? 'max-h-80 opacity-100' : 'max-h-0 opacity-0'
        }`}
      >
        {mounted && (
          <div className="h-80 bg-muted/70 text-xs">
            <TaskOutput task={task} sessionId={sessionId} onGrew={() => setHasNew(true)} />
          </div>
        )}
      </div>
    </div>
  )
}
