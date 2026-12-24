/**
 * assistantStore — 全局助手（✦ 标签）的会话状态
 *
 * 与文件夹对话（agentStore）完全解耦：不共享会话生命周期，只共享 stores/chat 的
 * 纯领域内核、分片规则与公共动作。状态按分片存（键是助手标签的 id，
 * 只有一块）——形状与 agentStore 一样，两个 store 的面板/动作/事件路由是同一套。
 *
 * 订阅同样记在 stores/chat/subscriptions 的订阅簿上（按标签登记、0→1 才订、1→0 才退），
 * 重连重订只有一个入口（wsClient.onOpen）。助手还多一步：挂上时若还没有会话，
 * 找回最近一条全局会话（folder NULL）；连上之前列表被拒的，连上后再找一次。
 *
 * 产品语义：助手是一条连续的长会话——打开即恢复最近一条全局会话（folder NULL），没有则新建；
 * 不提供切换 / 新建 / 删除（清空用 /clear，重建即删档重聊）。
 */

import { create } from 'zustand'
import { wsClient } from '@/api/wsClient'
import { rememberEvent } from '@/api/resume'
import {
  createSession,
  subscribeSession,
  unsubscribeSession,
  listSessionSummaries,
  sendMessage,
  abortSession,
  isSessionGone,
} from '@/api/agent'
import type { AgentErrorNotification } from '@/api/generated/AgentErrorNotification'
import type { AgentStreamEvent } from '@/api/generated/AgentStreamEvent'
import type { SessionMetadataNotification } from '@/api/generated/SessionMetadataNotification'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'
import { rpcNotifications } from '@/api/generated/rpcMethods'
import { useModelStore } from '@/stores/modelStore'

import {
  type ChatControls,
  type ChatShard,
  type Entry,
  applyEvent,
  applyShardEvent,
  chatControls,
  createSessionSubscriptions,
  createTabSubscriptions,
  emptyShard,
  errorToEvent,
  fillEmptyModel,
  localEntryId,
  markSessionGone,
  patchShard,
  patchShardsOfSession,
  shardFromSnapshot,
  thinkingToRpc,
} from '@/stores/chat'

interface AssistantStore extends ChatControls {
  chats: Record<string, ChatShard>
  /** 事件订阅（全局一次）与模型名单：幂等 */
  init(): Promise<void>
  /** 标签挂上：没分片就建；没会话就恢复最近一条全局会话；有会话就订阅 */
  attach(key: string): Promise<void>
  /** 标签卸下：退订（分片留着；订阅簿按登记退） */
  detach(key: string): void
  /** 断线重连后重新订阅 / 连上后重找还没定下来的会话 */
  resubscribe(): Promise<void>
  send(key: string, text: string): Promise<void>
  abort(key: string): Promise<void>
}

/** init 单例守卫：面板每次挂载都调 init()，事件处理只注册一次 */
let initialized = false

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

  /** 组件此刻挂着的标签（attach 的意图）：异步找会话回来时若已 detach 过，不再把标签挂上去 */
  const wanted = new Set<string>()
  /** attach 过、会话还没定下来的标签（列表被拒 / 还没有全局会话）：连上后重找一次 */
  const waiting = new Set<string>()

  /** 快照回填适配：回填给此刻还在的分片；会话已删时记一句并解开流式发送锁 */
  const applyAssistant = (tabs: string[], sessionId: string, snapshot: SessionSnapshot | null): boolean => {
    if (snapshot === null) {
      set({ chats: markSessionGone(get().chats, sessionId) })
      return false
    }
    const liveTabs = tabs.filter((key) => get().chats[key] !== undefined)
    if (liveTabs.length === 0) return false
    let chats = get().chats
    for (const key of liveTabs) {
      chats = patchShard(chats, key, (shard) => shardFromSnapshot(shard, sessionId, snapshot))
    }
    set({ chats })
    return true
  }

  /** 1→0（退订微任务里）：退会话订阅（在途 token 由会话簿先作废） */
  const releaseSubscription = (sessionId: string): void => {
    void unsubscribeSession(sessionId).catch(() => {})
  }

  const book = createTabSubscriptions({
    subscribe: (sessionId) => startSessionSubscription(sessionId),
    unsubscribe: (sessionId) => stopSessionSubscription(sessionId),
  })
  const subscriptions = createSessionSubscriptions(
    {
      subscribe: (sessionId, resume) =>
        resume === false ? subscribeSession(sessionId, { resume: false }) : subscribeSession(sessionId),
      unsubscribe: releaseSubscription,
      isGone: isSessionGone,
    },
    book,
  )

  function startSessionSubscription(sessionId: string): void {
    void subscriptions.subscribeInto(sessionId, applyAssistant)
  }

  function stopSessionSubscription(sessionId: string): void {
    subscriptions.unsubscribe(sessionId)
  }

  return {
    ...chatControls(host),

    chats: {},

    async init() {
      if (initialized) return
      initialized = true
      // 连接上的事先定好再去等建连：连接可能早于这里被建起来，登记晚了就收不到那次 onOpen
      let opened = false
      // 每次连上（含第一次与断线重连）都重订挂着的会话、重找还没定下来的会话：唯一入口
      wsClient.onOpen(() => {
        opened = true
        void get().resubscribe()
      })
      // 事件只投给订阅过的连接；按事件自带的 session_id 写进助手分片（别的会话没有它的分片，丢）
      wsClient.onNotification(rpcNotifications.agent_event, (raw) => {
        const n = raw as AgentStreamEvent
        rememberEvent(n)
        if (n.agent_id !== 'main') return
        set({ chats: applyShardEvent(get().chats, n) })
      })
      wsClient.onNotification(rpcNotifications.agent_error, (raw) => {
        const n = raw as AgentErrorNotification
        set({
          chats: patchShardsOfSession(get().chats, n.session_id, (shard) => ({
            ctx: applyEvent(shard.ctx, errorToEvent(n)),
          })),
        })
      })
      wsClient.onNotification(rpcNotifications.session_metadata, (raw) => {
        const n = raw as SessionMetadataNotification
        set({
          chats: patchShardsOfSession(get().chats, n.session_id, () => ({
            agents: [n.roster.main_agent, ...n.roster.sub_agents],
          })),
        })
      })
      // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
      await wsClient.connect().catch(() => {})
      // 已经开着的连接不会再发一次打开：自己补一遍
      if (!opened) void get().resubscribe()
      await useModelStore.getState().init()
      set({ chats: fillEmptyModel(get().chats, useModelStore.getState().defaultModel) })
    },

    async attach(key) {
      ensureShard(key)
      wanted.add(key)
      const shard = get().chats[key]
      if (shard === undefined) return
      let sessionId = shard.ctx.sessionId
      if (sessionId === null) {
        // 空白：恢复最近一条全局会话（folder NULL）；没有就留空地，第一句话发出时再建
        const all = await listSessionSummaries().catch(() => null)
        if (!wanted.has(key)) return
        if (all === null) {
          waiting.add(key)
          return
        }
        sessionId = all.find((s) => !s.folder)?.id ?? null
        if (sessionId === null) {
          waiting.add(key)
          return
        }
      }
      if (!wanted.has(key)) return
      waiting.delete(key)
      // 已经挂着这条会话（重复挂、或 send() 建会话后由它挂上）：不重订、不记账
      if (book.sessionOf(key) === sessionId) return
      book.attach(key, sessionId)
      // 订阅簿在 0→1 时会同步起订阅；同一拍里撤回退订的话沿用上一轮订阅
      await subscriptions.subscribeInto(sessionId, applyAssistant)
    },

    detach(key) {
      wanted.delete(key)
      waiting.delete(key)
      book.detach(key)
    },

    async resubscribe() {
      // 还挂着会话的标签重订：按会话分组、续不上快照按 applyAssistant 重建
      await subscriptions.resubscribe(book.entries())
      // 连上之前 attach 时没找回最近一条全局会话的（列表被拒 / 当时还没有）：连上后重试
      for (const key of [...waiting]) {
        if (wanted.has(key)) await get().attach(key)
      }
    },

    async send(key, text) {
      const shard = get().chats[key]
      const trimmed = text.trim()
      if (shard === undefined || shard.ctx.streaming || !trimmed) return
      // 空白对话：第一句话在这里把会话建出来
      if (!shard.ctx.sessionId) {
        let sessionId: string
        try {
          const created = await createSession({
            global: true,
            model: shard.model || undefined,
            thinking: thinkingToRpc(shard.thinking) ?? undefined,
          })
          sessionId = created.sessionId
        } catch (e) {
          console.error('[assistant] create session', e)
          return
        }
        // 标签挂到新会话上（0→1 订阅）；等快照落进分片（名册/历史）再接乐观条目
        waiting.delete(key)
        book.attach(key, sessionId)
        if (!(await subscriptions.subscribeInto(sessionId, applyAssistant))) return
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
