/**
 * 对话条目与上下文形状 —— 一条会话的状态（渲染单元 + 稳定 id 作 React key）
 *
 * 历史（history.ts）与实时流（events.ts）都落成这里同一组 Block：历史丢块、实时不丢
 * 这种分叉不会出现。
 */

import type { ToolArtifactRefView } from '@/api/generated/ToolArtifactRefView'
import type { UserQuestionView } from '@/api/generated/UserQuestionView'

// ─── 条目模型 ──────────────────────────────────────────────────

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
  /** 上下文用量（每步组装后 context_changed 事件刷新；null = 尚无数据） */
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

/** 工具参数摘要（argsSummary 那一行）：历史与实时调用都从它来 */
export function formatArgs(args: unknown): string {
  if (args && typeof args === 'object' && !Array.isArray(args)) {
    return Object.entries(args as Record<string, unknown>)
      .map(([k, v]) => `${k}: ${typeof v === 'string' ? v : JSON.stringify(v)}`)
      .slice(0, 100)
      .join(', ')
  }
  return ''
}