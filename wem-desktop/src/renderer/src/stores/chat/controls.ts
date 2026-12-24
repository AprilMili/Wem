/**
 * 一条对话的公共动作：助手（assistantStore）与文件夹对话（agentStore）共用。
 * 两边的 send / abort / 订阅各不相同，不在这里；这里只放两边逐字一样的那些：
 * 回答提问、审批、换模型与思考档位、压缩、看权限规则、折叠条目、清空。
 *
 * 每个动作第一个参数是分片键（开这条对话的那个标签的 id）：状态按会话分片存（shard.ts），
 * 动作只读写自己那块，不会碰到别的会话。两个 store 把「读一块 / 改一块」交进来就能用。
 */

import { compactSession, listPermissions, modelPart, resolvePermission, resolveQuestions, setSessionModel } from '@/api/agent'
import type { ApprovalDecision } from '@/api/agent'
import type { QuestionAnswerView } from '@/api/generated/QuestionAnswerView'
import type { ChatShard } from './shard.ts'
import { type SessionContext, hasThinking } from './entry.ts'
import { type ThinkingLevel, thinkingToRpc } from './thinking.ts'

/** 动作需要的读写口：按分片键取一块、给一块打补丁 */
export interface ChatShardHost {
  shard(key: string): ChatShard | undefined
  patch(key: string, next: Partial<ChatShard>): void
}

export function chatControls(host: ChatShardHost) {
  /** 给这块分片的 ctx 换一份；分片不在了就什么都不做 */
  function patchCtx(key: string, patch: (ctx: SessionContext) => SessionContext): void {
    const shard = host.shard(key)
    if (shard === undefined) return
    host.patch(key, { ctx: patch(shard.ctx) })
  }

  async function answerQuestions(key: string, answers: QuestionAnswerView[] | null): Promise<void> {
    const ctx = host.shard(key)?.ctx
    if (ctx === undefined || !ctx.sessionId) return
    const questions = ctx.pendingQuestions
    patchCtx(key, (current) => ({ ...current, pendingQuestions: [] }))
    try {
      await resolveQuestions(ctx.sessionId, answers)
    } catch (e) {
      console.error('[chat] answer questions', e)
      patchCtx(key, (current) => ({ ...current, pendingQuestions: questions }))
    }
  }

  async function approve(key: string, decision: ApprovalDecision): Promise<void> {
    const ctx = host.shard(key)?.ctx
    if (ctx === undefined || !ctx.sessionId || !ctx.pendingApproval) return
    const approvalId = ctx.pendingApproval.approvalId
    const pendingApproval = ctx.pendingApproval
    patchCtx(key, (current) => ({ ...current, pendingApproval: null }))
    try {
      await resolvePermission(ctx.sessionId, approvalId, decision)
    } catch (e) {
      console.error('[chat] resolvePermission', e)
      // 审批没送到 daemon：放回原处，别让这一轮永远等一个看不见的审批
      patchCtx(key, (current) => ({ ...current, pendingApproval }))
    }
  }

  async function setModel(key: string, selection: string): Promise<void> {
    // 本地留裸模型名（会话配置、芯片显示都是它）；发回 daemon 的是清单串
    host.patch(key, { model: modelPart(selection) })
    const sessionId = host.shard(key)?.ctx.sessionId
    if (sessionId) {
      await setSessionModel(sessionId, { model: selection }).catch((e) => console.error('[chat] set model', e))
    }
  }

  async function setThinking(key: string, level: ThinkingLevel): Promise<void> {
    host.patch(key, { thinking: level })
    const sessionId = host.shard(key)?.ctx.sessionId
    if (sessionId) {
      await setSessionModel(sessionId, { thinking: thinkingToRpc(level) }).catch((e) =>
        console.error('[chat] set thinking', e),
      )
    }
  }

  async function compact(key: string): Promise<void> {
    const ctx = host.shard(key)?.ctx
    if (ctx === undefined || !ctx.sessionId) return
    try {
      await compactSession(ctx.sessionId)
      patchCtx(key, (current) => ({ ...current, lastNotice: '✓ 上下文已压缩' }))
    } catch (e) {
      patchCtx(key, (current) => ({ ...current, lastNotice: `compact 失败: ${e}` }))
    }
  }

  async function showPermissions(key: string): Promise<void> {
    const ctx = host.shard(key)?.ctx
    if (ctx === undefined || !ctx.sessionId) return
    try {
      const rules = await listPermissions(ctx.sessionId)
      const text = rules.length
        ? rules
            .map((r) => `${r.behavior} ${r.source} ${r.value.tool_name}${r.value.rule_content ? `(${r.value.rule_content})` : ''}`)
            .join('\n')
        : '（无 deny/ask 规则 — bypass 下没有任何拦截）'
      patchCtx(key, (current) => ({ ...current, lastNotice: `Permission rules:\n${text}` }))
    } catch (e) {
      patchCtx(key, (current) => ({ ...current, lastNotice: `permissions 失败: ${e}` }))
    }
  }

  function toggleEntry(key: string, id: string): void {
    patchCtx(key, (ctx) => ({
      ...ctx,
      entries: ctx.entries.map((e) => {
        if (e.id !== id) return e
        if (e.kind === 'assistant' && hasThinking(e.blocks)) {
          return { ...e, thinkingOpen: !e.thinkingOpen }
        }
        if (e.kind === 'tool') return { ...e, open: !e.open }
        return e
      }),
    }))
  }

  function clearEntries(key: string): void {
    patchCtx(key, (ctx) => ({ ...ctx, entries: [] }))
  }

  /** 输入框草稿存进这块分片：切标签、换窗格都不丢，切回来接着写 */
  function setDraft(key: string, draft: string): void {
    host.patch(key, { draft })
  }

  /** 两个对话面板共有的命令分发：/model 由 ChatView 自己开模型浮层，/new 只有文件夹对话有 */
  function runCommand(key: string, name: string): void {
    if (name === '/compact') void compact(key)
    else if (name === '/permissions') void showPermissions(key)
    else if (name === '/clear') clearEntries(key)
  }

  return {
    answerQuestions,
    approve,
    setModel,
    setThinking,
    compact,
    showPermissions,
    toggleEntry,
    clearEntries,
    setDraft,
    runCommand,
  }
}

/** 这组动作的类型；两个 store 的接口都把它接上，面板按接口调用 */
export type ChatControls = ReturnType<typeof chatControls>