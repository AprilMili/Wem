import type { AgentEvent } from './generated/AgentEvent'
import type { AgentHistoryEntryView } from './generated/AgentHistoryEntryView'
import type { AgentUsageSnapshotView } from './generated/AgentUsageSnapshotView'
import type { CompactStatus } from './generated/CompactStatus'
import type { MessageView as ProtocolMessage } from './generated/MessageView'
import type { UserQuestionView } from './generated/UserQuestionView'

/** 时间线条目：对话面板的渲染单位，由历史与事件流共同产生。 */
export type Entry =
  | { kind: 'user'; id: string; content: string }
  | {
      kind: 'assistant'
      id: string
      content: string
      thinking?: string
    }
  | {
      kind: 'tool'
      id: string
      name: string
      argsSummary: string
      status: 'running' | 'done' | 'error'
      result?: string
    }
  | { kind: 'notice'; id: string; text: string }
  | {
      kind: 'boundary'
      id: string
      /** 分隔线上的说明，如「上下文已压缩」 */
      text: string
      /** 补充原因（回退原因等），悬停可见 */
      detail?: string
    }
  | { kind: 'error'; id: string; message: string }

export interface PendingApproval {
  approvalId: string
  toolName: string
  message: string
}

/**
 * 上下文信号与用量回报落到界面的形态：占用、预算与后台压缩状态来自 context_changed，
 * 服务商最近一次回报的用量来自 usage_reported。
 * 只留界面要显示的部分，占用的五类分账由上下文面板按需另取快照。
 */
export interface ChatUsage {
  used: number
  max: number
  /** 服务商最近一次回报的用量；还没有回报过就是 null，不显示成 0 */
  report: {
    input: number
    output: number
    cached: number
    cacheCreation: number
  } | null
  /** 后台压缩状态：只有 usage 事件携带；订阅快照回填时为未知 */
  compact?: CompactStatus
}

export interface ChatState {
  sessionId: string | null
  entries: Entry[]
  streaming: boolean
  pendingApproval: PendingApproval | null
  notice: string | null
  activity: string | null
  usage: ChatUsage | null
  queuedInputs: Array<{ id: string; text: string }>
  pendingQuestions: UserQuestionView[]
}

let entrySequence = 0

function nextId(prefix: string): string {
  entrySequence += 1
  return `${prefix}-${entrySequence}`
}

export function resetChatIds(): void {
  entrySequence = 0
}

export function emptyChatState(sessionId: string | null = null): ChatState {
  return {
    sessionId,
    entries: [],
    streaming: false,
    pendingApproval: null,
    notice: null,
    activity: null,
    usage: null,
    queuedInputs: [],
    pendingQuestions: [],
  }
}

/** 订阅快照里的上一轮占用：打开会话即可显示百分比，不必等下一条 context_changed 事件。 */
export function usageFromSnapshot(usage: AgentUsageSnapshotView): ChatUsage {
  // 没有样本时四个 token 是 null：不显示数字，也不拿 0 冒充一次测量
  const reported = usage.input_tokens != null || usage.output_tokens != null
  return {
    used: usage.context_used,
    max: usage.context_max,
    report: reported
      ? {
          input: usage.input_tokens ?? 0,
          output: usage.output_tokens ?? 0,
          cached: usage.cached_input_tokens ?? 0,
          cacheCreation: usage.cache_creation_input_tokens ?? 0,
        }
      : null,
  }
}

function formatArgs(args: unknown): string {
  if (!args || typeof args !== 'object' || Array.isArray(args)) return ''
  return Object.entries(args)
    .map(([key, value]) => {
      const rendered =
        typeof value === 'string' ? value : JSON.stringify(value)
      return `${key}: ${rendered}`
    })
    .join(', ')
    .slice(0, 120)
}

function appendAssistantText(
  state: ChatState,
  patch: { content?: string; thinking?: string },
): ChatState {
  const last = state.entries[state.entries.length - 1]
  if (last?.kind === 'assistant') {
    const content = patch.content
      ? last.content + patch.content
      : last.content
    const thinking = patch.thinking
      ? (last.thinking ?? '') + patch.thinking
      : last.thinking
    return {
      ...state,
      activity: null,
      entries: [
        ...state.entries.slice(0, -1),
        {
          ...last,
          content,
          thinking,
        },
      ],
    }
  }

  return {
    ...state,
    activity: null,
    entries: [
      ...state.entries,
      {
        kind: 'assistant',
        id: nextId('assistant'),
        content: patch.content ?? '',
        thinking: patch.thinking,
      },
    ],
  }
}

/** 历史边界在时间线上落成分隔行：这三类事实不能被丢弃，否则对话会「凭空跳变」。 */
const BOUNDARY_LABELS = {
  compact_boundary: '上下文已压缩',
  cleared: '已清空',
  rewound: '已回退',
} as const

/**
 * 把历史条目投影成时间线：压缩/清空/回退边界落成一行分隔，
 * 其余按消息内容块展开成用户、助手与工具条目。
 */
export function historyToEntries(history: AgentHistoryEntryView[]): Entry[] {
  const entries: Entry[] = []
  const toolIndexes = new Map<string, number>()

  for (const item of history) {
    if (item.type === 'message') {
      pushMessageEntries(entries, toolIndexes, item.message)
    } else if (item.type === 'run_ended') {
      // 运行终态由底部状态与历史页脚表达，时间线不插行
      continue
    } else {
      entries.push({
        kind: 'boundary',
        id: `boundary-${item.type}-${item.seq}`,
        text: BOUNDARY_LABELS[item.type],
        detail: item.type === 'rewound' ? item.reason : undefined,
      })
    }
  }

  return entries
}

function pushMessageEntries(
  entries: Entry[],
  toolIndexes: Map<string, number>,
  message: ProtocolMessage,
): void {
  // 一条消息落成时间线：conversation 按角色分派（用户侧带工具结果块的只回填工具卡）；
  // compact 是摘要替身、task / task_progress / timer 是机器心跳，都不进对话流；
  // 其余标签（notice、sub_agent 与业务标签）是一行系统提示
  switch (message.kind) {
    case 'conversation':
      if (message.role === 'assistant') {
        pushAssistantBlocks(entries, toolIndexes, message)
      } else if (message.content.some((block) => block.type === 'tool_result')) {
        fillToolResults(entries, toolIndexes, message)
      } else {
        pushUserBlocks(entries, message)
      }
      return
    case 'compact':
    case 'task':
    case 'task_progress':
    case 'timer':
      return
    default: {
      const text = visibleText(message)
      if (text) entries.push({ kind: 'notice', id: nextId('notice'), text })
    }
  }
}

/** 系统提示行的正文：Text 块逐行拼接，图片以占位行并入（与 TUI 的可见文本一致） */
function visibleText(message: ProtocolMessage): string {
  const lines: string[] = []
  for (const block of message.content) {
    if (block.type === 'text') lines.push(block.text)
    else if (block.type === 'image') lines.push(`[image] ${block.path}`)
  }
  return lines.join('\n')
}

function pushAssistantBlocks(
  entries: Entry[],
  toolIndexes: Map<string, number>,
  message: ProtocolMessage,
): void {
  for (const block of message.content) {
    if (block.type === 'text') {
      if (!block.text) continue
      entries.push({ kind: 'assistant', id: nextId('assistant'), content: block.text })
    } else if (block.type === 'tool_use') {
      toolIndexes.set(block.id, entries.length)
      entries.push({
        kind: 'tool',
        id: block.id,
        name: block.name,
        argsSummary: formatArgs(block.input),
        status: 'running',
      })
    }
  }
}

function pushUserBlocks(entries: Entry[], message: ProtocolMessage): void {
  for (const block of message.content) {
    if (block.type === 'text' && block.text) {
      entries.push({ kind: 'user', id: nextId('user'), content: block.text })
    }
  }
}

/** 工具结果消息不占对话行：结果块按 tool_use id 回填到对应的工具行 */
function fillToolResults(
  entries: Entry[],
  toolIndexes: Map<string, number>,
  message: ProtocolMessage,
): void {
  for (const block of message.content) {
    if (block.type !== 'tool_result') continue
    const index = toolIndexes.get(block.tool_use_id)
    const entry = index === undefined ? undefined : entries[index]
    if (entry?.kind !== 'tool') continue
    entry.status = block.is_error ? 'error' : 'done'
    const result = block.content
      .map((item) => {
        if (item.type === 'text') return item.text
        if (item.type === 'image') return `[image] ${item.path}`
        return ''
      })
      .filter(Boolean)
      .join('\n')
    entry.result = block.artifact
      ? [
          result,
          `[full output saved to: ${block.artifact.path} (${block.artifact.original_bytes} bytes)]`,
        ]
          .filter(Boolean)
          .join('\n')
      : result
  }
}

export function applyChatEvent(
  state: ChatState,
  event: AgentEvent,
): ChatState {
  switch (event.type) {
    case 'thinking_delta':
      return {
        ...appendAssistantText(state, { thinking: event.text }),
        activity: '思考中',
      }
    case 'text_delta':
      return appendAssistantText(state, { content: event.text })
    case 'input_queued':
      return {
        ...state,
        queuedInputs: [...state.queuedInputs, { id: event.id, text: event.text }],
      }
    case 'input_claimed': {
      const index = state.queuedInputs.findIndex((input) => input.id === event.id)
      if (index < 0) return state
      const input = state.queuedInputs[index]
      return {
        ...state,
        queuedInputs: [
          ...state.queuedInputs.slice(0, index),
          ...state.queuedInputs.slice(index + 1),
        ],
        entries: [...state.entries, { kind: 'user', id: input.id, content: input.text }],
      }
    }
    case 'tool_call_begin':
      return {
        ...state,
        activity: `${event.name}`,
        entries: [
          ...state.entries,
          {
            kind: 'tool',
            id: event.id,
            name: event.name,
            argsSummary: formatArgs(event.args),
            status: 'running',
          },
        ],
      }
    case 'tool_call_end':
      return {
        ...state,
        entries: state.entries.map((entry) =>
          entry.kind === 'tool' && entry.id === event.id
            ? {
                ...entry,
                // is_error 是协议给的结构化判决，不从文案前缀猜
                status: event.is_error ? 'error' : 'done',
                result: event.result_summary,
              }
            : entry,
        ),
      }
    case 'permission_required':
      return {
        ...state,
        pendingApproval: {
          approvalId: event.approval_id,
          toolName: event.tool_name,
          message: event.message,
        },
      }
    case 'user_question_required':
      return { ...state, pendingQuestions: event.questions }
    case 'system_notice':
      return { ...state, notice: event.text }
    case 'context_changed':
      // 信号自带小数字：占用、预算与压缩状态直接写，不另查快照；回报是另一件事，沿用已记下的那份
      return {
        ...state,
        usage: {
          used: event.used.total,
          max: event.budget_tokens,
          report: state.usage?.report ?? null,
          compact: event.compact,
        },
      }
    case 'usage_reported': {
      // 只记 token；占用走 context_changed
      const report = {
        input: event.report.input_tokens,
        output: event.report.output_tokens,
        cached: event.report.cached_input_tokens,
        cacheCreation: event.report.cache_creation_input_tokens,
      }
      return {
        ...state,
        usage: state.usage ? { ...state.usage, report } : { used: 0, max: 0, report },
      }
    }
    case 'phase_changed': {
      switch (event.phase) {
        case 'cancelling':
          // 取消可能来自别的客户端（TUI）：这一轮还在收尾，状态行要说清不是卡死
          return { ...state, activity: '取消中…' }
        // 其余阶段不展示：进行时状态行由增量与工具事件写，阶段词没有独立位置
        case 'initializing':
        case 'preparing_step':
        case 'streaming_model':
        case 'executing_tools':
        case 'completed':
        case 'cancelled':
        case 'failed':
          return state
        default: {
          const unknown: never = event.phase
          console.warn('[chat] 未处理的阶段', unknown)
          return state
        }
      }
    }
    case 'retry':
      // 模型调用失败正在退避：状态行说明第几次、等多久、原因，别显得卡死。
      // 结果由成功后的增量 / 下一个 retry / 最终 error 交代（usage_reported 与队列记账不擦它）
      return {
        ...state,
        activity: `模型调用失败，${Math.max(1, Math.round(event.delay_ms / 1000))}s 后重试（${event.attempt}/${event.max_attempts}）：${event.reason}`,
      }
    case 'tool_progress':
      // 单条工具的进度文字没有位置：工具行只分 运行中 / 完成 / 失败
      return state
    case 'step_progress':
      // 没有步数显示：进行时状态行只写当前动作
      return state
    case 'loop_end':
      // 一批工具跑完不代表整轮结束（压缩、排队续跑会让它继续转）：界面只认 run_settled
      return state
    case 'run_settled':
      return { ...state, streaming: false, activity: null }
    case 'error':
      return {
        ...state,
        streaming: false,
        activity: null,
        entries: [
          ...state.entries,
          { kind: 'error', id: nextId('error'), message: event.message },
        ],
      }
    default: {
      // 协议加了新事件而这里没落位：编译期报错（never）；运行期收到更新 daemon 的事件时留痕再忽略
      const unknown: never = event
      console.warn('[chat] 未处理的事件类型', unknown)
      return state
    }
  }
}
