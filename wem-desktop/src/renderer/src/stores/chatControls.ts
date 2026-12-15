/**
 * 一条对话的公共动作：助手（assistantStore）与文件夹对话（agentStore）共用。
 * 两边的 send / abort / 订阅各不相同，不在这里；这里只放两边逐字一样的那些：
 * 回答提问、审批、换模型与思考档位、压缩、看权限规则、折叠条目、清空。
 * 只认 ctx / model / thinking 三个字段，两边把自己的 set / get 交进来就能用。
 */

import { compactSession, listPermissions, resolvePermission, resolveQuestions, setSessionModel } from '@/api/agent'
import type { ApprovalDecision, QuestionAnswer } from '@/api/types'
import { type SessionContext, type ThinkingLevel, hasThinking, thinkingToRpc } from '@/stores/chat-kit'

/** 这组动作读写的状态；两个 store 都有这几个字段 */
interface ChatControlsState {
  ctx: SessionContext
  model: string
  thinking: ThinkingLevel
}

export function chatControls(
  set: (partial: Partial<ChatControlsState>) => void,
  get: () => ChatControlsState,
) {
  return {
    async answerQuestions(answers: QuestionAnswer[] | null): Promise<void> {
      const { ctx } = get()
      if (!ctx.sessionId) return
      const questions = ctx.pendingQuestions
      set({ ctx: { ...ctx, pendingQuestions: [] } })
      try {
        await resolveQuestions(ctx.sessionId, answers)
      } catch (e) {
        console.error('[chat] answer questions', e)
        const current = get().ctx
        set({ ctx: { ...current, pendingQuestions: questions } })
      }
    },

    async approve(decision: ApprovalDecision): Promise<void> {
      const { ctx } = get()
      if (!ctx.sessionId || !ctx.pendingApproval) return
      const approvalId = ctx.pendingApproval.approvalId
      set({ ctx: { ...ctx, pendingApproval: null } })
      await resolvePermission(ctx.sessionId, approvalId, decision).catch((e) =>
        console.error('[chat] resolvePermission', e),
      )
    },

    async setModel(model: string): Promise<void> {
      set({ model })
      const { ctx } = get()
      if (ctx.sessionId) {
        await setSessionModel(ctx.sessionId, { model }).catch((e) => console.error('[chat] set model', e))
      }
    },

    async setThinking(level: ThinkingLevel): Promise<void> {
      set({ thinking: level })
      const { ctx } = get()
      if (ctx.sessionId) {
        await setSessionModel(ctx.sessionId, { thinking: thinkingToRpc(level) }).catch((e) =>
          console.error('[chat] set thinking', e),
        )
      }
    },

    async compact(): Promise<void> {
      const { ctx } = get()
      if (!ctx.sessionId) return
      try {
        await compactSession(ctx.sessionId)
        set({ ctx: { ...get().ctx, lastNotice: '✓ 上下文已压缩' } })
      } catch (e) {
        set({ ctx: { ...get().ctx, lastNotice: `compact 失败: ${e}` } })
      }
    },

    async showPermissions(): Promise<void> {
      const { ctx } = get()
      if (!ctx.sessionId) return
      try {
        const rules = await listPermissions(ctx.sessionId)
        const text = rules.length
          ? rules
              .map((r) => `${r.behavior} ${r.source} ${r.value.tool_name}${r.value.rule_content ? `(${r.value.rule_content})` : ''}`)
              .join('\n')
          : '（无 deny/ask 规则 — bypass 默认放行 + 危险路径拦截）'
        set({ ctx: { ...get().ctx, lastNotice: `Permission rules:\n${text}` } })
      } catch (e) {
        set({ ctx: { ...get().ctx, lastNotice: `permissions 失败: ${e}` } })
      }
    },

    toggleEntry(id: string): void {
      const ctx = get().ctx
      set({
        ctx: {
          ...ctx,
          entries: ctx.entries.map((e) => {
            if (e.id !== id) return e
            if (e.kind === 'assistant' && hasThinking(e.blocks)) {
              return { ...e, thinkingOpen: !e.thinkingOpen }
            }
            if (e.kind === 'tool') return { ...e, open: !e.open }
            return e
          }),
        },
      })
    },

    clearEntries(): void {
      set({ ctx: { ...get().ctx, entries: [] } })
    },
  }
}

/** 这组动作的类型；两个 store 的接口都把它接上，面板按接口调用 */
export type ChatControls = ReturnType<typeof chatControls>