/**
 * 事件归约：AgentEvent → 新的 SessionContext（applyEvent），外加 agent.error 通知转事件
 *
 * 纯函数（ctx + event → 新 ctx）。流式追加只换最后那条 assistant，其余条目
 * 保持同一对象（渲染层 memo 靠它）。
 */

import type { AgentErrorNotification } from '@/api/generated/AgentErrorNotification'
import type { AgentEvent } from '@/api/generated/AgentEvent'
import { type Entry, type SessionContext, formatArgs, localEntryId } from './entry.ts'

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
                // is_error 是协议给的结构化判决，不从文案前缀猜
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
    case 'usage_reported':
      // 桌面端不记 token 账：回报只给统计页与终端
      return ctx
    case 'context_changed':
      // 信号自带小数字：占用与预算直接写，不另查快照
      return { ...ctx, usage: { used: ev.used.total, max: ev.budget_tokens } }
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
      // 结果由成功后的增量 / 下一个 retry / 最终 error 交代（usage_reported 与队列记账不擦它）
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

/** agent.error 通知 → 归约事件（send 的 rpc 已返回 ok、turn 启动失败的异步通知） */
export function errorToEvent(n: AgentErrorNotification): AgentEvent {
  return { type: 'error', message: n.error }
}