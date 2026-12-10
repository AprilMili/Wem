/**
 * DiffPanel — 右栏「diff」：这次会话里 agent 改过哪些文件
 *
 * 先说清能做到哪一步：会话事件里留着工具调用（参数摘要）与结果摘要，没有改动前后的
 * 全文，所以这里给的是**文件级**清单——哪个文件、哪个工具、成没成、结果摘要。
 * 不画「前后对比」那种 diff：没有前后文，画出来就是假的。
 */

import { useMemo, useState } from 'react'
import { ChevronRight, FileDiff } from 'lucide-react'
import { blocksText } from '@/stores/chat-kit'
import type { Entry } from '@/stores/chat-kit'
import { useAgentStore } from '@/stores/agentStore'

/** 会改文件的工具（read_file 之类只读的不算） */
const CHANGE_TOOLS = new Set(['write_file', 'apply_patch', 'file_edit', 'multi_edit'])

/** 补丁类工具的路径在补丁正文里，参数摘要拿不到 */
const MULTI_FILE = '（补丁：文件在补丁正文里）'

type ToolEntry = Extract<Entry, { kind: 'tool' }>

interface ChangeGroup {
  path: string
  calls: ToolEntry[]
}

/** 参数摘要里 `path: xxx` 那一段就是被改的文件（formatArgs 按参数顺序拼） */
function pathFromArgs(argsSummary: string): string | null {
  const matched = /(?:^|, )path: ([^,]+)/.exec(argsSummary)
  return matched === null ? null : matched[1]
}

function groupChanges(entries: Entry[]): ChangeGroup[] {
  const groups = new Map<string, ChangeGroup>()
  for (const entry of entries) {
    if (entry.kind !== 'tool' || !CHANGE_TOOLS.has(entry.name)) continue
    const path = pathFromArgs(entry.argsSummary) ?? MULTI_FILE
    const group = groups.get(path)
    if (group) group.calls.push(entry)
    else groups.set(path, { path, calls: [entry] })
  }
  return [...groups.values()]
}

function statusLabel(entry: ToolEntry): string {
  if (entry.status === 'running') return '改着'
  if (entry.status === 'error') return '失败'
  return '改完'
}

function statusClass(entry: ToolEntry): string {
  if (entry.status === 'running') return 'text-yellow-600'
  if (entry.status === 'error') return 'text-destructive'
  return 'text-green-600'
}

export function DiffPanel() {
  const entries = useAgentStore((s) => s.ctx.entries)
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set())
  const groups = useMemo(() => groupChanges(entries), [entries])

  if (groups.length === 0) {
    return (
      <p className="px-3 py-4 text-center text-xs text-muted-foreground">
        这次会话里还没有文件改动。
        <br />
        改动前后全文不在事件流里，所以这里只列「改了哪些文件」与每处改动的摘要。
      </p>
    )
  }

  const toggle = (path: string) =>
    setExpanded((previous) => {
      const next = new Set(previous)
      if (next.has(path)) next.delete(path)
      else next.add(path)
      return next
    })

  return (
    <nav className="py-1">
      {groups.map((group) => {
        const open = expanded.has(group.path)
        return (
          <div key={group.path}>
            <button
              onClick={() => toggle(group.path)}
              title={group.path}
              className="flex w-full cursor-pointer items-center gap-1 rounded-md px-2 py-1 text-xs text-foreground hover:bg-accent/50"
            >
              <ChevronRight
                className={`h-3 w-3 shrink-0 text-muted-foreground transition-transform ${open ? 'rotate-90' : ''}`}
              />
              <FileDiff className="h-3 w-3 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate text-left">{group.path}</span>
              <span className="text-[11px] text-muted-foreground">{group.calls.length}</span>
            </button>
            {open &&
              group.calls.map((call) => {
                const resultText = blocksText(call.result)
                return (
                  <div key={call.id} className="px-2 py-1 pl-6 text-[11px]">
                    <p className="flex items-center gap-1.5">
                      <span className="font-medium text-foreground">{call.name}</span>
                      <span className={statusClass(call)}>{statusLabel(call)}</span>
                    </p>
                    {call.argsSummary !== '' && (
                      <p className="mt-0.5 break-all text-muted-foreground" title={call.argsSummary}>
                        {call.argsSummary.length > 240 ? `${call.argsSummary.slice(0, 240)}…` : call.argsSummary}
                      </p>
                    )}
                    {resultText !== '' && (
                      <pre className="mt-0.5 max-h-40 overflow-auto whitespace-pre-wrap break-all rounded bg-muted/40 p-1 text-[10px] text-muted-foreground">
                        {resultText}
                      </pre>
                    )}
                  </div>
                )
              })}
          </div>
        )
      })}
    </nav>
  )
}