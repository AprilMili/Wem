/**
 * assistantStore — 全局助手（✦ 标签）的会话状态
 *
 * 与文件夹对话（agentStore）完全解耦：不共享会话生命周期，只共享 chat-kit 的纯领域内核、
 * chatShard 的分片规则与 chatControls 的公共动作。状态按分片存（键是助手标签的 id，
 * 只有一块）——形状与 agentStore 一样，两个 store 的面板/动作/事件路由是同一套。
 *
 * 产品语义：助手是一条连续的长会话——打开即恢复最近一条全局会话（folder NULL），没有则新建；
 * 不提供切换 / 新建 / 删除（清空用 /clear，重建即删档重聊）。
 */

import { create } from 'zustand'
import { wsClient } from '@/api/ws'
import { rememberEvent } from '@/api/resume'
import {
  createSession,
  subscribeSession,
  unsubscribeSession,
  listSessionSummaries,
  sendMessage,
  abortSession,
} from '@/api/agent'
import type { AgentErrorNotification } from '@/api/types'
import type { AgentStreamEvent } from '@/api/generated/AgentStreamEvent'
import type { SessionMetadataNotification } from '@/api/generated/SessionMetadataNotification'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'
import { rpcNotifications } from '@/api/generated/rpcMethods'
import { useModelStore } from '@/stores/modelStore'
import { ASSISTANT_TAB_ID } from '@/layout/windowModel'
import { type ChatControls, chatControls } from '@/stores/chatControls'
import { type ChatShard, applyShardEvent, emptyShard, patchShard } from '@/stores/chatShard'
import { applyEvent, emptyContext, entriesOf, localEntryId, thinkingToRpc, errorToEvent, type Entry } from '@/stores/chat-kit'

interface AssistantStore extends ChatControls {
  chats: Record<string, ChatShard>
  /** 事件订阅（全局一次）与模型名单：幂等 */
  init(): Promise<void>
  /** 标签挂上：没分片就建；没会话就恢复最近一条全局会话；有会话就订阅 */
  attach(key: string): Promise<void>
  /** 标签卸下：有会话就退订（分片留着） */
  detach(key: string): void
  /** 断线重连后重新订阅 */
  resubscribe(): Promise<void>
  send(key: string, text: string): Promise<void>
  abort(key: string): Promise<void>
}

/** init 单例守卫：面板每次挂载都调 init()，事件处理只注册一次 */
let initialized = false

function withSnapshot(chats: Record<string, ChatShard>, key: string, id: string, snapshot: SessionSnapshot): Record<string, ChatShard> {
  return patchShard(chats, key, (shard) => ({
    ctx: { ...emptyContext(), sessionId: id, entries: entriesOf(snapshot.main_agent.history) },
    model: snapshot.main_agent.config.model || shard.model,
    agents: [snapshot.roster.main_agent, ...snapshot.roster.sub_agents],
  }))
}

export const useAssistantStore = create<AssistantStore>((set, get) => {
  const host = {
    shard: (key: string): ChatShard | undefined => get().chats[key],
    patch: (key: string, next: Partial<ChatShard>): void => set({ chats: patchShard(get().chats, key, () => next) }),
  }

  const ensureShard = (key: string): void => {
    if (get().chats[key] !== undefined) return
    set({
      chats: {
        ...get().chats,
        [key]: { ...emptyShard(null, false), model: useModelStore.getState().defaultModel },
      },
    })
  }

  return {
    ...chatControls(host),

    chats: {},

    async init() {
      if (initialized) return
      initialized = true
      // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
      await wsClient.connect().catch(() => {})
      // 事件只投给订阅过的连接；按事件自带的 session_id 写进助手分片（别的会话没有它的分片，丢）
      wsClient.onNotification(rpcNotifications.agent_event, (raw) => {
        const n = raw as AgentStreamEvent
        rememberEvent(n)
        if (n.agent_id !== 'main') return
        set({ chats: applyShardEvent(get().chats, n) })
      })
      wsClient.onNotification(rpcNotifications.agent_error, (raw) => {
        const n = raw as AgentErrorNotification
        const chats = get().chats
        let next = chats
        for (const [key, shard] of Object.entries(chats)) {
          if (shard.ctx.sessionId === n.session_id) {
            next = { ...next, [key]: { ...shard, ctx: applyEvent(shard.ctx, errorToEvent(n)) } }
          }
        }
        if (next !== chats) set({ chats: next })
      })
      wsClient.onNotification(rpcNotifications.session_metadata, (raw) => {
        const n = raw as SessionMetadataNotification
        const chats = get().chats
        let next = chats
        for (const [key, shard] of Object.entries(chats)) {
          if (shard.ctx.sessionId === n.session_id) {
            next = {
              ...next,
              [key]: { ...shard, agents: [n.roster.main_agent, ...n.roster.sub_agents] },
            }
          }
        }
        if (next !== chats) set({ chats: next })
      })
      // 事件订阅跟着旧连接销毁，连接层重连上了要重新订阅
      wsClient.onReconnect(() => {
        void get().resubscribe()
      })
      // 第一次连上之前 attach 拿不到会话（list 被拒）：连上时重新挂一遍
      wsClient.onOpen(() => {
        for (const key of Object.keys(get().chats)) void get().attach(key)
      })
      await useModelStore.getState().init()
      const defaultModel = useModelStore.getState().defaultModel
      const chats = get().chats
      let changed = false
      const next: Record<string, ChatShard> = {}
      for (const [key, shard] of Object.entries(chats)) {
        if (shard.model === '') {
          next[key] = { ...shard, model: defaultModel }
          changed = true
        } else {
          next[key] = shard
        }
      }
      if (changed) set({ chats: next })
    },

    async attach(key) {
      ensureShard(key)
      const shard = get().chats[key]
      if (shard === undefined) return
      let sessionId = shard.ctx.sessionId
      if (sessionId === null) {
        // 空白：恢复最近一条全局会话（folder NULL）；没有就留空地，第一句话发出时再建
        const all = await listSessionSummaries().catch(() => [])
        sessionId = all.find((s) => !s.folder)?.id ?? null
      }
      if (sessionId === null) return
      try {
        const snapshot = await subscribeSession(sessionId, { resume: false })
        set({ chats: withSnapshot(get().chats, key, sessionId, snapshot) })
      } catch (e) {
        console.error('[assistant] subscribe', e)
      }
    },

    detach(key) {
      const sessionId = get().chats[key]?.ctx.sessionId ?? null
      if (sessionId !== null) void unsubscribeSession(sessionId).catch(() => {})
    },

    async resubscribe() {
      for (const [key, shard] of Object.entries(get().chats)) {
        const sessionId = shard.ctx.sessionId
        if (sessionId === null) continue
        // 续传上了就不动，等补发的事件；没续传上才按快照重建
        const snapshot = await subscribeSession(sessionId).catch(() => null)
        if (snapshot !== null && snapshot.main_agent.resumed_from == null) {
          set({ chats: withSnapshot(get().chats, key, sessionId, snapshot) })
        }
      }
    },

    async send(key, text) {
      const shard = get().chats[key]
      const trimmed = text.trim()
      if (shard === undefined || shard.ctx.streaming || !trimmed) return
      // 空白对话：第一句话在这里把会话建出来
      if (!shard.ctx.sessionId) {
        try {
          const { sessionId } = await createSession({
            global: true,
            model: shard.model || undefined,
            thinking: thinkingToRpc(shard.thinking) ?? undefined,
          })
          const snapshot = await subscribeSession(sessionId, { resume: false })
          set({
            chats: patchShard(get().chats, key, (s) => ({
              ctx: { ...s.ctx, sessionId },
              agents: [snapshot.roster.main_agent, ...snapshot.roster.sub_agents],
            })),
          })
        } catch (e) {
          console.error('[assistant] create session', e)
          return
        }
      }
      const current = get().chats[key]
      const sessionId = current?.ctx.sessionId ?? null
      if (current === undefined || sessionId === null) return
      const user: Entry = {
        kind: 'user',
        id: localEntryId(current.ctx.entries),
        blocks: [{ kind: 'text', text: trimmed }],
      }
      set({
        chats: patchShard(get().chats, key, (s) => ({
          ctx: { ...s.ctx, entries: [...s.ctx.entries, user], streaming: true, activity: '思考中…' },
        })),
      })
      try {
        await sendMessage(sessionId, trimmed)
      } catch (e) {
        console.error('[assistant] send', e)
        set({
          chats: patchShard(get().chats, key, (s) => ({
            ctx: {
              ...s.ctx,
              streaming: false,
              activity: null,
              entries: [
                ...s.ctx.entries,
                { kind: 'error', id: localEntryId(s.ctx.entries), message: String(e) },
              ],
            },
          })),
        })
      }
    },

    async abort(key) {
      const shard = get().chats[key]
      const sessionId = shard?.ctx.sessionId ?? null
      if (shard === undefined || sessionId === null) return
      await abortSession(sessionId).catch(() => {})
      // ZCode 式中止状态行（只在跑动中止时插；空闲点击不留痕）
      set({
        chats: patchShard(get().chats, key, (s) => ({
          ctx: {
            ...s.ctx,
            streaming: false,
            activity: null,
            entries: s.ctx.streaming
              ? [...s.ctx.entries, { kind: 'notice', id: localEntryId(s.ctx.entries), text: '已停止' }]
              : s.ctx.entries,
          },
        })),
      })
    },
  }
})

/** 助手标签的固定分片键 */
export const ASSISTANT_SHARD = ASSISTANT_TAB_ID
