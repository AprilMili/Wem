/**
 * TaskOutput — 某一个任务的输出流（只读，按字符 offset 轮询增量）
 *
 * 取自 session.task_output：offset 是**字符**偏移，每次返回 offset 之后那一段，
 * 所以是追加而非全量重拉。客户端只留尾部（400 行 / 60k 字符）并明示。
 * 终态（按任务行的 phase）后停轮询；读失败立刻停并说明原因。
 */

import { useEffect, useRef, useState } from 'react'
import { readTaskOutput } from '@/api/tasks'

import type { RosterEntryView } from '@/api/generated/RosterEntryView'

/** 轮询间隔：输出是追加写，一秒一次跟得上手 */
const POLL_MS = 1000
const TAIL_LINES = 400
const TAIL_CHARS = 60_000
const HINT = 'px-3 py-2 text-xs text-muted-foreground'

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

export function TaskOutput({
  task,
  sessionId,
  onGrew,
}: {
  task: RosterEntryView
  /** 这个任务属于哪条会话（输出按会话 + 任务 id 取） */
  sessionId: string | null
  onGrew?: () => void
}) {
  const [output, setOutput] = useState('')
  const [trimmed, setTrimmed] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const consumedRef = useRef(0)
  const bufferRef = useRef('')
  const outputRef = useRef<HTMLPreElement>(null)
  /** 状态在轮询里要读最新值，但它的变化不该重启轮询（会清掉已读输出） */
  const phaseRef = useRef(task.status)
  phaseRef.current = task.status
  // 轮询跑起来后不因回调换引用重新开始（会清掉已读输出）
  const onGrewRef = useRef(onGrew)
  onGrewRef.current = onGrew

  useEffect(() => {
    if (sessionId === null) return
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
          task.id,
          consumedRef.current === 0 ? null : consumedRef.current,
        )
        if (cancelled) return
        if (result.has_output && result.output !== '') {
          // offset 按字符算（daemon 侧 .chars() 跳）：用码点计数
          consumedRef.current += [...result.output].length
          const merged = trimTail(bufferRef.current + result.output)
          bufferRef.current = merged.text
          setOutput(merged.text)
          if (merged.trimmed) setTrimmed(true)
          setFailure(null)
          onGrewRef.current?.()
        }
      } catch (error) {
        if (cancelled) return
        setFailure(error instanceof Error ? error.message : String(error))
        stopped = true
        return
      }
      const phase = phaseRef.current
      // phase 为 null 是 agent 行（不是任务，没有阶段可言）：不停，等它变了再说
      if (phase !== null && phase !== 'running') stopped = true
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
  }, [sessionId, task.id])

  useEffect(() => {
    const element = outputRef.current
    if (element !== null) element.scrollTop = element.scrollHeight
  }, [output])

  if (sessionId === null) return <p className={HINT}>还没有会话</p>

  return (
    <div className="flex h-full min-h-0 flex-col">
      {trimmed && (
        <p className="shrink-0 bg-warning/10 px-2 py-1 text-xs text-warning">
          只显示最近 {TAIL_LINES} 行（更早的输出在 daemon 的任务输出里，界面暂不支持读全文）
        </p>
      )}
      {failure !== null ? (
        <p className={`${HINT} text-danger`}>读输出失败：{failure}</p>
      ) : output === '' ? (
        <p className={HINT}>还没有输出</p>
      ) : (
        <pre
          ref={outputRef}
          className="min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-all px-2 py-1 font-mono text-xs text-foreground [scrollbar-gutter:stable]"
        >
          {output}
        </pre>
      )}
    </div>
  )
}