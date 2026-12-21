/**
 * 一条对话的公共动作：助手（assistantStore）与文件夹对话（agentStore）共用。
 * 两边的 send / abort / 订阅各不相同，不在这里；这里只放两边逐字一样的那些：
 * 回答提问、审批、换模型与思考档位、压缩、看权限规则、折叠条目、清空。
 *
 * 每个动作第一个参数是分片键（开这条对话的那个标签的 id）：状态按会话分片存（chatShard），
 * 动作只读写自己那块，不会碰到别的会话。两个 store 把「读一块 / 改一块」交进来就能用。
 */

import { compactSession, listPermissions, modelPart, resolvePermission, resolveQuestions, setSessionModel } from '@/api/agent'
import type { ApprovalDecision, QuestionAnswerView } from '@/api/types'
import type { ChatShard } from '@/stores/chatShard'
import { type ThinkingLevel, hasThinking, thinkingToRpc } from '@/stores/chat-kit'

/** 动作需要的读写口：按分片键取一块、给一块打补丁 */
export interface ChatShardHost {
  shard(key: string): ChatShard | undefined
  patch(key: string, next: Partial<ChatShard>): void
}

export function chatControls(host: ChatShardHost) {
  return {
    async answerQuestions(key: string, answers: QuestionAnswerView[] | null): Promise<void> {
      const shard = host.shard(key)
      const ctx = shard?.ctx
      if (shard === undefined || ctx === undefined || !ctx.sessionId) return
      const questions = ctx.pendingQuestions
      host.patch(key, { ctx: { ...ctx, pendingQuestions: [] } })
      try {
        await resolveQuestions(ctx.sessionId, answers)
      } catch (e) {
        console.error('[chat] answer questions', e)
        const current = host.shard(key)?.ctx
        if (current !== undefined) host.patch(key, { ctx: { ...current, pendingQuestions: questions } })
      }
    },

    async approve(key: string, decision: ApprovalDecision): Promise<void> {
      const ctx = host.shard(key)?.ctx
      if (ctx === undefined || !ctx.sessionId || !ctx.pendingApproval) return
      const approvalId = ctx.pendingApproval.approvalId
      host.patch(key, { ctx: { ...ctx, pendingApproval: null } })
      await resolvePermission(ctx.sessionId, approvalId, decision).catch((e) =>
        console.error('[chat] resolvePermission', e),
      )
    },

    async setModel(key: string, selection: string): Promise<void> {
      // 本地留裸模型名（会话配置、芯片显示都是它）；发回 daemon 的是清单串
      host.patch(key, { model: modelPart(selection) })
      const sessionId = host.shard(key)?.ctx.sessionId
      if (sessionId) {
        await setSessionModel(sessionId, { model: selection }).catch((e) => console.error('[chat] set model', e))
      }
    },

    async setThinking(key: string, level: ThinkingLevel): Promise<void> {
      host.patch(key, { thinking: level })
      const sessionId = host.shard(key)?.ctx.sessionId
      if (sessionId) {
        await setSessionModel(sessionId, { thinking: thinkingToRpc(level) }).catch((e) =>
          console.error('[chat] set thinking', e),
        )
      }
    },

    async compact(key: string): Promise<void> {
      const ctx = host.shard(key)?.ctx
      if (ctx === undefined || !ctx.sessionId) return
      try {
        await compactSession(ctx.sessionId)
        host.patch(key, { ctx: { ...(host.shard(key)?.ctx ?? ctx), lastNotice: '✓ 上下文已压缩' } })
      } catch (e) {
        host.patch(key, { ctx: { ...(host.shard(key)?.ctx ?? ctx), lastNotice: `compact 失败: ${e}` } })
      }
    },

    async showPermissions(key: string): Promise<void> {
      const ctx = host.shard(key)?.ctx
      if (ctx === undefined || !ctx.sessionId) return
      try {
        const rules = await listPermissions(ctx.sessionId)
        const text = rules.length
          ? rules
              .map((r) => `${r.behavior} ${r.source} ${r.value.tool_name}${r.value.rule_content ? `(${r.value.rule_content})` : ''}`)
              .join('\n')
          : '（无 deny/ask 规则 — bypass 下没有任何拦截）'
        host.patch(key, { ctx: { ...(host.shard(key)?.ctx ?? ctx), lastNotice: `Permission rules:\n${text}` } })
      } catch (e) {
        host.patch(key, { ctx: { ...(host.shard(key)?.ctx ?? ctx), lastNotice: `permissions 失败: ${e}` } })
      }
    },

    toggleEntry(key: string, id: string): void {
      const ctx = host.shard(key)?.ctx
      if (ctx === undefined) return
      host.patch(key, {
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

    clearEntries(key: string): void {
      const ctx = host.shard(key)?.ctx
      if (ctx === undefined) return
      host.patch(key, { ctx: { ...ctx, entries: [] } })
    },
  }
}

/** 这组动作的类型；两个 store 的接口都把它接上，面板按接口调用 */
export type ChatControls = ReturnType<typeof chatControls>
