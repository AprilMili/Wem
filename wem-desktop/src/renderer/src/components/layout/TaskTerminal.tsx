/**
 * TaskTerminal — 底栏的后台任务输出（只读）
 *
 * 清单：会话 roster 的 tasks 行（id / 命令摘要 / 状态字串）。
 * 输出：按**字符** offset 轮询 `session.task_output` 增量追加，不做全量重拉。
 * 只读：这里没有输入框——要敲命令是在对话里让 agent 跑 `shell_exec`。
 *
 * 协议暂时没给的字段（时长、退出码、耗时、stdout/stderr 区分、输出全文入口）在
 * 界面上如实写「暂不可用」，不拿假数字填空。
 */

import { useEffect, useRef, useState } from 'react'
import { Terminal } from 'lucide-react'
import { readTaskOutput } from '@/api/tasks'
import { taskActivity } from '@/api/taskStatus'
import { useAgentStore } from '@/stores/agentStore'

/** 轮询间隔：输出是追加写，一秒一次跟得上手，也不至于把回环打满 */
const POLL_MS = 1000
/** 客户端只留尾部这么多行/字符：daemon 的完整输出在任务输出文件里，协议没有读全文的入口 */
const TAIL_LINES = 400
const TAIL_CHARS = 60_000

const HINT = 'px-3 py-2 text-[11px] text-muted-foreground'

/** 只留尾部；返回是否真的截过 */
function trimTail(text: string): { text: string; trimmed: boolean } {
  let trimmed = false
  let lines = text.split('\n')
  if (lines.length > TAIL_LINES) {
    lines = lines.slice(lines.length - TAIL_LINES)
    trimmed = true
  }
  let joined = lines.join('\n')
  if (joined.length > TAIL_CHARS) {
    joined = joined.slice(joined.length - TAIL_CHARS)
    trimmed = true
  }
  return { text: joined, trimmed }
}

export function TaskTerminal() {
  const sessionId = useAgentStore((s) => s.ctx.sessionId)
  const tasks = useAgentStore((s) => s.tasks)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [output, setOutput] = useState('')
  const [trimmed, setTrimmed] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const consumedRef = useRef(0)
  /** 累积的尾部文本（做上限裁剪时要在它上面算，不能依赖 setState 回调） */
  const bufferRef = useRef('')
  const outputRef = useRef<HTMLPreElement>(null)

  // 选中的任务不在了（登记被清）就退到第一个；任务列表变了也不留悬空选中
  const selected = tasks.find((task) => task.id === selectedId) ?? tasks[0] ?? null
  // 状态在轮询里要读到最新的，但它的变化不该重启轮询（那会把已读的输出清掉）
  const statusRef = useRef('')
  statusRef.current = selected?.status ?? ''

  useEffect(() => {
    if (sessionId === null || selected === null) return
    // 换任务：从头读
    setOutput('')
    setTrimmed(false)
    setFailure(null)
    consumedRef.current = 0
    bufferRef.current = ''
    let cancelled = false
    let stopped = false

    const pull = async (): Promise<void> => {
      if (cancelled || stopped) return
      try {
        const result = await readTaskOutput(
          sessionId,
          selected.id,
          consumedRef.current === 0 ? null : consumedRef.current,
        )
        if (cancelled) return
        if (result.has_output && result.output !== '') {
          // offset 按字符算（daemon 侧 .chars() 跳）：用码点计数，不能用 JS 的 length
          consumedRef.current += [...result.output].length
          const merged = trimTail(bufferRef.current + result.output)
          bufferRef.current = merged.text
          setOutput(merged.text)
          if (merged.trimmed) setTrimmed(true)
          setFailure(null)
        }
      } catch (error) {
        if (cancelled) return
        // 任务不存在 / 没有可读输出：说明白并停轮询，不空转
        setFailure(error instanceof Error ? error.message : String(error))
        stopped = true
        return
      }
      if (taskActivity(statusRef.current) === 'finished') stopped = true
    }

    void pull()
    const timer = setInterval(() => {
      if (stopped) {
        clearInterval(timer)
        return
      }
      void pull()
    }, POLL_MS)
    return () => {
      cancelled = true
      clearInterval(timer)
    }
  }, [sessionId, selected?.id])

  // 输出追加后贴底（这里不需要"跟随意图"那套：只读、没有上滚读历史的场景）
  useEffect(() => {
    const element = outputRef.current
    if (element !== null) element.scrollTop = element.scrollHeight
  }, [output])

  if (sessionId === null) {
    return <p className={HINT}>先在文件夹对话里开一个会话：后台任务属于会话的工作目录</p>
  }
  if (tasks.length === 0) {
    return (
      <p className={HINT}>
        这个会话还没有后台任务。
        <br />
        让 agent 跑一个长时间命令（例如 `shell_exec` 带 run_in_background），任务会出现在这里，人和它看同一份输出。
      </p>
    )
  }

  return (
    <div className="flex h-44 min-h-0 text-[11px]">
      {/* 任务清单：id + 命令摘要 + 状态字串 */}
      <div className="w-56 shrink-0 overflow-y-auto border-r border-border">
        {tasks.map((task) => {
          const active = task.id === selected?.id
          const running = taskActivity(task.status) === 'active'
          return (
            <button
              key={task.id}
              onClick={() => setSelectedId(task.id)}
              title={`${task.id} · ${task.status}`}
              className={`flex w-full items-center gap-1.5 px-2 py-1 text-left cursor-pointer ${
                active ? 'bg-accent/60 text-foreground' : 'hover:bg-accent/30 text-muted-foreground'
              }`}
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${running ? 'bg-yellow-500' : 'bg-muted-foreground/50'}`} />
              <span className="min-w-0 flex-1 truncate">{task.summary || task.id}</span>
              <span className="shrink-0 text-[10px]">{running ? '在跑' : '已结束'}</span>
            </button>
          )
        })}
      </div>

      {/* 输出：只读 */}
      <div className="flex min-w-0 flex-1 flex-col">
        {selected !== null && (
          <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border/60 px-2 py-0.5 text-[10px] text-muted-foreground">
            <Terminal className="h-3 w-3" />
            <span className="min-w-0 max-w-[40%] truncate font-mono text-foreground" title={selected.summary}>
              {selected.summary || selected.id}
            </span>
            <span>状态：{selected.status || '（未给）'}</span>
            <span title="状态取自 daemon 的登记状态列，取值未在协议里固定">（来源：登记状态列）</span>
            <span className="ml-auto">运行时长 · 退出码 · 耗时：暂不可用（协议未提供）</span>
          </div>
        )}
        {trimmed && (
          <p className="shrink-0 bg-amber-500/10 px-2 py-0.5 text-[10px] text-amber-700">
            只显示最近 {TAIL_LINES} 行（更早的输出在 daemon 的任务输出里，界面暂不支持读全文）
          </p>
        )}
        {failure !== null ? (
          <p className={`${HINT} text-destructive`}>读输出失败：{failure}</p>
        ) : output === '' ? (
          <p className={HINT}>还没有输出</p>
        ) : (
          <pre
            ref={outputRef}
            className="min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-all px-2 py-1 font-mono text-[11px] text-foreground"
          >
            {output}
          </pre>
        )}
        <p className="shrink-0 px-2 py-0.5 text-[10px] text-muted-foreground/70">
          只读 · stdout 与 stderr 为合并输出（协议未区分）
        </p>
      </div>
    </div>
  )
}
