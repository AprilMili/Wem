/**
 * chat-kit — 对话领域纯函数与类型（助手 / 文件夹对话共享内核）
 *
 * 助手会话与文件夹会话在 store 层完全解耦（各自生命周期、互不引用），
 * 但渲染单元与事件语义是同一套：条目模型、事件归约（applyEvent）、
 * 历史重建（entriesOf）全部收在这里——零 zustand、零 API 依赖，
 * 两个 store + ChatView 共用，改一处两端同步。
 *
 * 归约只有一套：历史（entriesOf 读协议 ContentBlock）与实时流（applyEvent）
 * 都把内容落成同一组 Block，所以「历史丢块、实时不丢」这种分叉不会出现。
 */

import type {
  AgentErrorNotification,
  AgentEvent,
  ContentBlockView,
  UserQuestionView,
} from '@/api/types'
import type { MessageView as ProtocolMessage } from '@/api/generated/MessageView'
import type { AgentHistoryPageView } from '@/api/generated/AgentHistoryPageView'
import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'
import type { ReadinessLevelView } from '@/api/generated/ReadinessLevelView'
import type { ThinkingLevelView } from '@/api/generated/ThinkingLevelView'
import type { ToolArtifactRefView } from '@/api/generated/ToolArtifactRefView'

// ─── 条目模型（渲染单元；稳定 id 作 React key） ─────────────────

/**
 * 消息内容块的界面形态，与协议 ContentBlock 一一对应。
 * 协议将来加新块类型时落成 raw：界面宁可摊出原始 JSON，也不静默少一段。
 */
export type Block =
  | { kind: 'text'; text: string }
  | { kind: 'thinking'; text: string }
  /**
   * 本消息调用了这个工具。工具卡片自己是一行（结果要独立展示与折叠），
   * 这个块只保留调用发生在消息里的位置。
   */
  | { kind: 'tool-ref'; toolUseId: string }
  | { kind: 'image'; path: string }
  | { kind: 'raw'; blockType: string; json: string }

export type Entry =
  | { kind: 'user'; id: string; blocks: Block[] }
  | {
      kind: 'assistant'
      id: string
      blocks: Block[]
      /** 思考折叠态（默认收起） */
      thinkingOpen?: boolean
    }
  | {
      kind: 'tool'
      /** 就是协议里的 tool_use id：历史回填与实时流共用同一套身份 */
      id: string
      name: string
      argsSummary: string
      /** 完整参数的 JSON（展开时看）；历史与实时都有 */
      argsJson: string
      status: 'running' | 'done' | 'error'
      /** 结果的块（文本 / 图片占位 / 未知块）；空 = 还没结果 */
      result: Block[]
      /** 完整结果已落盘时的引用，卡片里单独一行说明去哪看全文 */
      artifact: ToolArtifactRefView | null
      /** 这条结果后台化成任务时带的 task_id（协议 ToolResult.task_id）：任务卡凭它挂到发起它的工具后面 */
      taskId?: string | null
      open?: boolean
    }
  | { kind: 'notice'; id: string; text: string }
  | { kind: 'error'; id: string; message: string }

/** 工具行（工具卡片组件的入参类型） */
export type ToolEntry = Extract<Entry, { kind: 'tool' }>

export interface PendingApproval {
  approvalId: string
  toolName: string
  message: string
  suggestions: unknown[]
}

/** 单个对话上下文的完整状态（一个会话一份；助手/文件夹各持一份） */
export interface SessionContext {
  sessionId: string | null
  entries: Entry[]
  streaming: boolean
  pendingApproval: PendingApproval | null
  pendingQuestions: UserQuestionView[]
  /** 系统提示条（后台任务通知、/compact 结果等；最新一条即可，不进消息流） */
  lastNotice: string | null
  /** 进行时状态行文案（「正在执行 shell_exec…」；null = 空闲） */
  activity: string | null
  /** 上下文用量（每次模型调用后 Usage 事件刷新；null = 尚无数据） */
  usage: { used: number; max: number } | null
}

export function emptyContext(): SessionContext {
  return {
    sessionId: null,
    entries: [],
    streaming: false,
    pendingApproval: null,
    pendingQuestions: [],
    lastNotice: null,
    activity: null,
    usage: null,
  }
}

/**
 * 没有协议身份的行的 key：乐观插入的用户消息、提示行、错误行，以及实时流里
 * 还没落盘的那条 assistant。身份就是「它在列表里的位置」——entries 只追加、
 * 不插入不删除（clearEntries 清空后重新计数），所以同一次会话内不会撞。
 * 历史回填不用它：那边有消息 seq，重建多少次结果都一样。
 */
export function localEntryId(entries: readonly Entry[]): string {
  return `l${entries.length}`
}

// ─── 思考档位（会话级单旋钮） ──────────────────────────────────

/** 'default' = 不设会话档，由后端按 模型 > 端点 > 全局 合流；其余就是线上四档 */
export type ThinkingLevel = 'default' | ThinkingLevelView

export const THINKING_OPTIONS: Array<{ value: ThinkingLevel; label: string }> = [
  { value: 'default', label: '默认' },
  { value: 'off', label: '关闭' },
  { value: 'low', label: '低' },
  { value: 'medium', label: '中' },
  { value: 'high', label: '高' },
]

/** 档位 → RPC thinking 字段（'default' → null = 跟随下层） */
export function thinkingToRpc(t: ThinkingLevel): ThinkingLevelView | null {
  return t === 'default' ? null : t
}

// ─── 块查询（渲染层要的三个投影） ──────────────────────────────

/** 正文（复制按钮用；思考与工具引用不算正文） */
export function blocksText(blocks: readonly Block[]): string {
  return blocks
    .filter((block) => block.kind === 'text')
    .map((block) => block.text)
    .join('\n')
}

/** 思考正文（一个 assistant 行一个折叠区，块按出现顺序拼起来） */
export function thinkingText(blocks: readonly Block[]): string {
  return blocks
    .filter((block) => block.kind === 'thinking')
    .map((block) => block.text)
    .join('\n\n')
}

export function hasThinking(blocks: readonly Block[]): boolean {
  return blocks.some((block) => block.kind === 'thinking')
}

// ─── 装配自检发现的显示文本 ────────────────────────────────────

function readinessLevelLabel(level: ReadinessLevelView): string {
  switch (level) {
    case 'error':
      return '[错误]'
    case 'warning':
      return '[警告]'
    default: {
      // 档位表新增一档而这里没跟上：编译期报错；运行期如实写下陌生档位，不冒充已知两档
      const unknown: never = level
      return `[${String(unknown)}]`
    }
  }
}

/** 一条自检发现的显示文本：档位词 + 原因（与 TUI 的 /status 同一套档位词） */
export function readinessLine(finding: ReadinessFindingView): string {
  return `${readinessLevelLabel(finding.level)} ${finding.message}`
}

// ─── 协议块 → 界面块 ──────────────────────────────────────────

function asBlock(block: ContentBlockView): Block {
  switch (block.type) {
    case 'text':
      return { kind: 'text', text: block.text }
    case 'thinking':
      return { kind: 'thinking', text: block.text }
    case 'image':
      return { kind: 'image', path: block.path }
    default: {
      // 类型上到不了这里（联合里只剩 tool_use / tool_result，它们另走分支），
      // 但线上可能出现更新的块类型：保留原文比丢掉更能说明「这里少显示了一段」。
      const unknown = block as { type: string }
      return { kind: 'raw', blockType: unknown.type, json: JSON.stringify(block) }
    }
  }
}

function formatArgs(args: unknown): string {
  if (args && typeof args === 'object' && !Array.isArray(args)) {
    return Object.entries(args as Record<string, unknown>)
      .map(([k, v]) => `${k}: ${typeof v === 'string' ? v : JSON.stringify(v)}`)
      .slice(0, 100)
      .join(', ')
  }
  return ''
}

// ─── 历史重建（会话恢复） ──────────────────────────────────────

/** 一页历史里的消息，重建成界面上的条目。key 取自协议，重建两次结果一致 */
export function entriesOf(history: AgentHistoryPageView): Entry[] {
  const entries: Entry[] = []
  /** 工具行按 tool_use id 索引：结果在后面的消息里回来时按它回填 */
  const tools = new Map<string, ToolEntry>()
  for (const item of history.entries) {
    // 压缩边界 / 清空 / 回退 / 运行终态不进时间线
    if (item.type === 'message') pushMessage(entries, tools, item.seq, item.message)
  }
  return entries
}

function pushMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  // 角色由消息语义类别决定：助手回复归 Wem，system 发送者不进时间线，其余归用户
  if (message.kind === 'assistant') {
    pushAssistantMessage(entries, tools, seq, message)
    return
  }
  if (message.sender === 'system') return
  pushUserMessage(entries, tools, seq, message)
}

function pushAssistantMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  const blocks: Block[] = []
  const calls: ToolEntry[] = []
  for (const block of message.content) {
    if (block.type === 'tool_use') {
      blocks.push({ kind: 'tool-ref', toolUseId: block.id })
      calls.push({
        kind: 'tool',
        id: block.id,
        name: block.name,
        argsSummary: formatArgs(block.input),
        argsJson: JSON.stringify(block.input, null, 2),
        status: 'running',
        result: [],
        artifact: null,
      })
      continue
    }
    if (block.type === 'tool_result') {
      // 助手消息里不该有结果块；历史是外部数据，能对上就回填，对不上不猜
      fillResult(tools.get(block.tool_use_id), block)
      continue
    }
    const block0 = asBlock(block)
    if (block0.kind === 'text' && !block0.text) continue
    blocks.push(block0)
  }
  // 只有工具引用的消息不单独成行：工具卡片自己就是那一行
  if (blocks.some((block) => block.kind !== 'tool-ref')) {
    entries.push({ kind: 'assistant', id: `m${seq}`, blocks })
  }
  for (const call of calls) {
    tools.set(call.id, call)
    entries.push(call)
  }
}

function pushUserMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  const blocks: Block[] = []
  for (const block of message.content) {
    if (block.type === 'tool_result') {
      fillResult(tools.get(block.tool_use_id), block)
      continue
    }
    if (block.type === 'tool_use') {
      // 用户消息里不该有调用；保留成 raw 而不是丢掉（有东西发生过，只是不认识）
      blocks.push({ kind: 'raw', blockType: block.type, json: JSON.stringify(block) })
      continue
    }
    const block0 = asBlock(block)
    if (block0.kind === 'text' && !block0.text) continue
    blocks.push(block0)
  }
  // 只带工具结果的消息不是用户说的话，不占一行
  if (blocks.length === 0) return
  const text = blocksText(blocks)
  if (blocks.every((block) => block.kind === 'text') && text.startsWith('[Summary of earlier conversation')) {
    entries.push({ kind: 'notice', id: `m${seq}`, text: '␡ ' + text })
    return
  }
  entries.push({ kind: 'user', id: `m${seq}`, blocks })
}

function fillResult(
  tool: ToolEntry | undefined,
  block: Extract<ContentBlockView, { type: 'tool_result' }>,
): void {
  if (tool === undefined) return
  tool.status = block.is_error ? 'error' : 'done'
  tool.result = block.content.map(asBlock)
  tool.artifact = block.artifact
  tool.taskId = block.task_id
  // 错误是用户最要看的：默认就展开
  if (tool.status === 'error' && tool.open === undefined) tool.open = true
}

// ─── 事件归约（纯函数：ctx + event → 新 ctx） ───────────────────

type AssistantEntry = Extract<Entry, { kind: 'assistant' }>

/** 尾部是同类块就接着写，否则另起一块：块边界就是内容边界 */
function appendText(entry: AssistantEntry, text: string): AssistantEntry {
  const blocks = entry.blocks
  const last = blocks[blocks.length - 1]
  if (last?.kind === 'text') {
    return { ...entry, blocks: [...blocks.slice(0, -1), { kind: 'text', text: last.text + text }] }
  }
  return { ...entry, blocks: [...blocks, { kind: 'text', text }] }
}

function appendThinking(entry: AssistantEntry, text: string): AssistantEntry {
  const blocks = entry.blocks
  const last = blocks[blocks.length - 1]
  if (last?.kind === 'thinking') {
    return { ...entry, blocks: [...blocks.slice(0, -1), { kind: 'thinking', text: last.text + text }] }
  }
  return { ...entry, blocks: [...blocks, { kind: 'thinking', text }] }
}

/**
 * 追加正文/思考的目标行：最后一条 assistant，没有就新建。
 *
 * 这里不是启发式：协议里 tool_use 结束一条 assistant 消息，工具之后的新正文
 * 是下一条消息，本来就该另起一行。所以「最后一条不是 assistant」= 新消息。
 */
function appendToAssistant(entries: Entry[], write: (entry: AssistantEntry) => AssistantEntry): Entry[] {
  const last = entries[entries.length - 1]
  if (last?.kind === 'assistant') {
    return [...entries.slice(0, -1), write(last)]
  }
  const fresh: AssistantEntry = { kind: 'assistant', id: localEntryId(entries), blocks: [] }
  return [...entries, write(fresh)]
}

export function applyEvent(ctx: SessionContext, ev: AgentEvent): SessionContext {
  switch (ev.type) {
    case 'text_delta': {
      return {
        ...ctx,
        activity: null,
        entries: appendToAssistant(ctx.entries, (entry) => appendText(entry, ev.text)),
      }
    }
    case 'thinking_delta': {
      return {
        ...ctx,
        activity: '思考中…',
        entries: appendToAssistant(ctx.entries, (entry) => appendThinking(entry, ev.text)),
      }
    }
    case 'tool_call_begin': {
      // 调用发生在哪条消息里：记成块；这条消息只有工具调用时不留空行（那行由卡片自己占）
      const last = ctx.entries[ctx.entries.length - 1]
      const entries =
        last?.kind === 'assistant'
          ? [
              ...ctx.entries.slice(0, -1),
              { ...last, blocks: [...last.blocks, { kind: 'tool-ref' as const, toolUseId: ev.id }] },
            ]
          : ctx.entries
      return {
        ...ctx,
        activity: `正在执行 ${ev.name}…`,
        entries: [
          ...entries,
          {
            kind: 'tool',
            id: ev.id,
            name: ev.name,
            argsSummary: formatArgs(ev.args),
            argsJson: JSON.stringify(ev.args, null, 2),
            status: 'running' as const,
            result: [],
            artifact: null,
          },
        ],
      }
    }
    case 'tool_call_end':
      return {
        ...ctx,
        entries: ctx.entries.map((entry) =>
          entry.kind === 'tool' && entry.id === ev.id
            ? {
                ...entry,
                // is_error 是协议给的结构化判决，不再从文案前缀猜
                status: ev.is_error ? ('error' as const) : ('done' as const),
                result: [{ kind: 'text' as const, text: ev.result_summary }],
                ...(ev.is_error ? { open: entry.open ?? true } : {}),
              }
            : entry,
        ),
      }
    case 'permission_required':
      return {
        ...ctx,
        pendingApproval: {
          approvalId: ev.approval_id,
          toolName: ev.tool_name,
          message: ev.message,
          suggestions: ev.suggestions,
        },
      }
    case 'user_question_required':
      return { ...ctx, pendingQuestions: ev.questions }
    case 'system_notice':
      return { ...ctx, lastNotice: `ℹ ${ev.text}` }
    case 'usage':
      return { ...ctx, usage: { used: ev.context_used, max: ev.context_max } }
    case 'phase_changed': {
      switch (ev.phase) {
        case 'cancelling':
          // 取消可能由别的客户端发起（TUI）：这一轮还在收尾，状态行要说清不是卡死
          return { ...ctx, activity: '取消中…' }
        // 其余阶段不展示：桌面端的进行时状态行由增量与工具事件写（思考中… / 正在执行 X…），
        // 阶段词是终端 header 那一行的写法，这里没有对应位置
        case 'initializing':
        case 'preparing_step':
        case 'streaming_model':
        case 'executing_tools':
        case 'completed':
        case 'cancelled':
        case 'failed':
          return ctx
        default: {
          const unknown: never = ev.phase
          console.warn('[chat] 未处理的阶段', unknown)
          return ctx
        }
      }
    }
    case 'retry':
      // 模型调用失败正在退避：状态行说明第几次、等多久、为什么，别显得卡死。
      // 结果由成功后的增量 / 下一个 retry / 最终 error 交代（usage 与队列记账不擦它）
      return {
        ...ctx,
        activity: `模型调用失败，${Math.max(1, Math.round(ev.delay_ms / 1000))}s 后重试（${ev.attempt}/${ev.max_attempts}）：${ev.reason}`,
      }
    case 'input_queued':
    case 'input_claimed':
      // 桌面端还没有排队区（SessionContext 不存排队输入）：排队与出队都不展示
      return ctx
    case 'tool_progress':
      // 单条工具的进度文字没有位置：工具行只分 运行中 / 完成 / 失败
      return ctx
    case 'step_progress':
      // 没有步数显示：进行时状态行只写当前动作
      return ctx
    case 'loop_end':
      // 一批工具跑完不代表整轮结束（压缩、排队续跑会让它继续转）：界面只认 run_settled
      return ctx
    case 'run_settled':
      return {
        ...ctx,
        streaming: false,
        activity: null,
        pendingApproval: null,
        pendingQuestions: [],
      }
    case 'error':
      return {
        ...ctx,
        streaming: false,
        activity: null,
        entries: [
          ...ctx.entries,
          { kind: 'error', id: localEntryId(ctx.entries), message: ev.message },
        ],
      }
    default: {
      // 协议加了新事件而这里没落位：编译期报错（never）；运行期收到更新 daemon 的事件时留痕再忽略
      const unknown: never = ev
      console.warn('[chat] 未处理的事件类型', unknown)
      return ctx
    }
  }
}

// ─── 通知体判别（两个 store 的订阅入口共用） ───────────────────

export type { AgentErrorNotification }

/** agent.error 通知 → 归约事件（send 的 rpc 已返回 ok、turn 启动失败的异步通知） */
export function errorToEvent(n: AgentErrorNotification): AgentEvent {
  return { type: 'error', message: n.error }
}
