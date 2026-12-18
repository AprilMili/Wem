/**
 * agentStore — 文件夹对话（● 标签）的会话状态
 *
 * 状态按会话分片存：`chats[分片键]`，分片键是开这条对话的标签的 id（`chat:<会话 id>`，
 * 还没建会话的空白对话是 `chat:new:…`）——窗口区能同时开多个会话标签，每块分片是它自己的
 * ctx / 模型 / 成员 / 任务 / 未读，互不干扰（chatShard 的纯函数定规则）。
 *
 * 订阅按标签来：标签挂上（attach）就订它的会话，卸下（detach）退订；同一条会话被几个标签
 * 挂着有计数，0→1 才订、1→0 才退。事件只投给订阅过的连接，按事件自带的 session_id 写进
 * 装着那条会话的分片（applyShardEvent），不认「此刻看着谁」。
 *
 * 与全局助手（assistantStore）完全解耦：本店只管绑定文件夹的会话；助手会话（folder NULL）
 * 不在本店视野内（列表过滤掉）。共享的纯领域内核在 chat-kit，两店一样的动作在 chatControls。
 */

import { create } from 'zustand'
import { wsClient } from '@/api/ws'
import { rememberEvent } from '@/api/resume'
import {
  createSession,
  destroySession,
  listSessionSummaries,
  subscribeAgent,
  subscribeSession,
  unsubscribeAgent,
  unsubscribeSession,
  sendMessage,
  sendSubAgentMessage,
  abortSession,
  cancelAgent,
} from '@/api/agent'
import type { AgentErrorNotification, SessionSummary } from '@/api/types'
import type { AgentStreamEvent } from '@/api/generated/AgentStreamEvent'
import type { AgentSnapshotView } from '@/api/generated/AgentSnapshotView'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'
import type { SessionMetadataNotification } from '@/api/generated/SessionMetadataNotification'
import { rpcNotifications } from '@/api/generated/rpcMethods'
import { useModelStore } from '@/stores/modelStore'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { chatTabId } from '@/layout/windowModel'
import { CACHE_KEYS, listCache } from '@/api/listCache'
import { type ChatControls, chatControls } from '@/stores/chatControls'
import {
  type ChatShard,
  applyShardEvent,
  emptyShard,
  findShardKey,
  patchShard,
} from '@/stores/chatShard'
import {
  applyEvent,
  emptyContext,
  entriesOf,
  localEntryId,
  thinkingToRpc,
  errorToEvent,
  type Entry,
} from '@/stores/chat-kit'

interface AgentStore extends ChatControls {
  /** 按标签 id 索引的会话分片 */
  chats: Record<string, ChatShard>
  /** 全部文件夹的对话列表（不含助手会话） */
  sessions: SessionSummary[]
  /** 这份 sessions 是什么时候拿到的（缓存命中时是写入缓存那刻）；null = 还没拿到过 */
  sessionsAt: number | null

  /** 事件订阅（全局一次）与模型名单：幂等 */
  init(): Promise<void>
  /** 拉全部文件夹的对话列表（不含助手会话） */
  refreshSessions(): Promise<void>
  /** 新建一块空白对话的分片（标签由调用方开）；会话在第一句话发出时才建，归 folder */
  newBlank(tabKey: string, folder: string): void
  /** 标签挂上：没有分片就建一个；有会话就订阅（同一条会话被几个标签挂着有计数，只订一次） */
  attach(tabKey: string, sessionId: string | null): Promise<void>
  /** 标签卸下：最后一个挂这条会话的标签走了就退订（分片留着，切回来重新订阅拿快照） */
  detach(tabKey: string): void
  /** 断线重连后把每块有会话的分片重新订一遍 */
  resubscribe(): Promise<void>
  destroySession(id: string): Promise<void>
  selectAgent(key: string, agentId: string): Promise<void>
  send(key: string, text: string): Promise<void>
  abort(key: string): Promise<void>
}

/** init 单例守卫：面板每次挂载都调 init()，事件处理只注册一次 */
let initialized = false

/**
 * 每条会话被几个标签挂着：0→1 订阅，1→0 退订。
 * 模块级的表，跟 store 一样长：标签挂/卸是 UI 生命周期，不进状态。
 */
const attached = new Map<string, number>()
/** 正在订的会话：两个标签同时挂同一条只发一次 subscribe */
const subscribing = new Map<string, Promise<void>>()

/** 按会话快照重建一块分片（订阅回来 / 断线补不上时） */
function withSessionSnapshot(
  chats: Record<string, ChatShard>,
  key: string,
  id: string,
  snapshot: SessionSnapshot,
): Record<string, ChatShard> {
  return patchShard(chats, key, (shard) => ({
    ctx: { ...emptyContext(), sessionId: id, entries: entriesOf(snapshot.main_agent.history) },
    model: snapshot.main_agent.config.model || shard.model,
    agents: [snapshot.roster.main_agent, ...snapshot.roster.sub_agents],
    tasks: snapshot.roster.tasks,
    selectedAgent: 'main',
    blankRequested: false,
    pendingFolder: null,
  }))
}

/** 按一个成员的快照重建一块分片（选中成员时） */
function withAgentSnapshot(
  chats: Record<string, ChatShard>,
  key: string,
  sessionId: string,
  agentId: string,
  snapshot: AgentSnapshotView,
): Record<string, ChatShard> {
  return patchShard(chats, key, () => ({
    ctx: {
      ...emptyContext(),
      sessionId,
      entries: entriesOf(snapshot.history),
      pendingApproval: snapshot.pending_approval
        ? {
            approvalId: snapshot.pending_approval.approval_id,
            toolName: snapshot.pending_approval.tool_name,
            message: snapshot.pending_approval.message,
            suggestions: snapshot.pending_approval.suggestions,
          }
        : null,
      pendingQuestions: snapshot.pending_question?.questions ?? [],
    },
    selectedAgent: agentId,
  }))
}

/** 离开一条会话：停掉 daemon 侧为这条连接转发的它的流。选中成员不是主 agent 时它另有一条，一并退 */
async function releaseSession(sessionId: string, selectedAgent: string): Promise<void> {
  if (selectedAgent !== 'main') await unsubscribeAgent(sessionId, selectedAgent).catch(() => {})
  await unsubscribeSession(sessionId).catch(() => {})
}

export const useAgentStore = create<AgentStore>((set, get) => {
  const host = {
    shard: (key: string): ChatShard | undefined => get().chats[key],
    patch: (key: string, next: Partial<ChatShard>): void =>
      set({ chats: patchShard(get().chats, key, () => next) }),
  }

  /** 订一条会话并把快照写进它的分片；同一条会话同时只发一次 */
  const subscribeInto = async (key: string, sessionId: string): Promise<void> => {
    const pending = subscribing.get(sessionId)
    if (pending !== undefined) {
      await pending
      return
    }
    const run = (async () => {
      try {
        const snapshot = await subscribeSession(sessionId, { resume: false })
        // 分片可能已经被删/换了键：按此刻的表找装着这条会话的那块
        const chats = get().chats
        const target = chats[key] !== undefined ? key : findShardKey(chats, sessionId)
        if (target !== null) set({ chats: withSessionSnapshot(chats, target, sessionId, snapshot) })
      } catch (e) {
        console.error('[agent] subscribe', e)
      }
    })()
    subscribing.set(sessionId, run)
    try {
      await run
    } finally {
      if (subscribing.get(sessionId) === run) subscribing.delete(sessionId)
    }
  }

  return {
    ...chatControls(host),

    chats: {},
    sessions: [],
    sessionsAt: null,

    async init() {
      // 先用上次缓存的列表立刻画（stale-while-revalidate）：不等连接，也不等 daemon
      if (get().sessionsAt === null) {
        const cached = listCache.read<SessionSummary[]>(CACHE_KEYS.sessions)
        if (cached !== null) set({ sessions: cached.value, sessionsAt: cached.at })
      }
      if (initialized) return
      initialized = true
      // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
      await wsClient.connect().catch(() => {})
      // 连上之前发出的 sessions.list 会被「WS 未连接」拒掉：每次连上都补拉一遍
      wsClient.onOpen(() => {
        void get().refreshSessions()
      })
      // 事件只投给订阅过的连接；按事件自带的 session_id 写进装着那条会话的分片
      wsClient.onNotification(rpcNotifications.agent_event, (raw) => {
        const n = raw as AgentStreamEvent
        rememberEvent(n)
        set({ chats: applyShardEvent(get().chats, n) })
      })
      wsClient.onNotification(rpcNotifications.session_metadata, (raw) => {
        const n = raw as SessionMetadataNotification
        const key = findShardKey(get().chats, n.session_id)
        if (key === null) return
        set({
          chats: patchShard(get().chats, key, () => ({
            agents: [n.roster.main_agent, ...n.roster.sub_agents],
            tasks: n.roster.tasks,
          })),
        })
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
      // 事件订阅跟着旧连接销毁，连接层重连上了要重新订阅
      wsClient.onReconnect(() => {
        void get().resubscribe()
      })
      // 第一次连上之前 attach 的订阅会被「WS 未连接」拒掉：连上时把挂着的会话再订一遍
      wsClient.onOpen(() => {
        void get().resubscribe()
      })
      await useModelStore.getState().init()
      const defaultModel = useModelStore.getState().defaultModel
      // 还没定模型的分片（空白对话）用默认模型
      const chats = get().chats
      const patched: Record<string, ChatShard> = {}
      let changed = false
      for (const [key, shard] of Object.entries(chats)) {
        if (shard.model === '') {
          patched[key] = { ...shard, model: defaultModel }
          changed = true
        } else {
          patched[key] = shard
        }
      }
      if (changed) set({ chats: patched })
    },

    async refreshSessions() {
      const all = await listSessionSummaries().catch(() => null)
      // 没连上或失败了：留着缓存那份，等 onOpen 补拉
      if (all === null) return
      // 助手会话（folder NULL）归 assistantStore 域，这里一律过滤
      const mine = all.filter((s) => s.folder)
      const at = Date.now()
      set({ sessions: mine, sessionsAt: at })
      listCache.write(CACHE_KEYS.sessions, mine, at)
      // 绑着会话的标签跟着会话标题改：标题是会话的，不是标签自己起的
      const windowStore = useWindowStore.getState()
      for (const [tabId, tab] of Object.entries(windowStore.panes.tabs)) {
        if (tab.sessionId === undefined) continue
        const title = mine.find((s) => s.id === tab.sessionId)?.title
        if (title !== undefined && title !== '' && title !== tab.title) windowStore.retitle(tabId, title)
      }
    },

    newBlank(tabKey, folder) {
      set({
        chats: {
          ...get().chats,
          [tabKey]: { ...emptyShard(folder, true), model: useModelStore.getState().defaultModel },
        },
      })
    },

    async attach(tabKey, sessionId) {
      const chats = get().chats
      if (chats[tabKey] === undefined) {
        // 布局恢复出来的标签，或空白对话：分片还没建
        const folders = useFolderStore.getState()
        const folder =
          sessionId === null ? (folders.dir ?? (folders.personalDir === '' ? null : folders.personalDir)) : null
        set({
          chats: {
            ...chats,
            [tabKey]: { ...emptyShard(folder, sessionId === null), model: useModelStore.getState().defaultModel },
          },
        })
      }
      if (sessionId === null) return
      const count = (attached.get(sessionId) ?? 0) + 1
      attached.set(sessionId, count)
      if (count > 1) return
      await subscribeInto(tabKey, sessionId)
    },

    detach(tabKey) {
      const shard = get().chats[tabKey]
      const sessionId = shard?.ctx.sessionId
      if (shard === undefined || sessionId === undefined || sessionId === null) return
      const count = (attached.get(sessionId) ?? 1) - 1
      if (count > 0) {
        attached.set(sessionId, count)
        return
      }
      attached.delete(sessionId)
      void releaseSession(sessionId, shard.selectedAgent)
    },

    async resubscribe() {
      // 每块挂着会话的分片各订各的：续传上了等补发，没续传上按快照重建
      for (const [key, shard] of Object.entries(get().chats)) {
        const sessionId = shard.ctx.sessionId
        if (sessionId === null) continue
        if (shard.selectedAgent === 'main') {
          const snapshot = await subscribeSession(sessionId).catch(() => null)
          if (snapshot !== null && snapshot.main_agent.resumed_from == null) {
            set({ chats: withSessionSnapshot(get().chats, key, sessionId, snapshot) })
          }
        } else {
          const snapshot = await subscribeAgent(sessionId, shard.selectedAgent).catch(() => null)
          if (snapshot !== null && snapshot.resumed_from == null) {
            set({ chats: withAgentSnapshot(get().chats, key, sessionId, shard.selectedAgent, snapshot) })
          }
        }
      }
    },

    async destroySession(id) {
      await destroySession(id).catch(() => {})
      set({ sessions: get().sessions.filter((s) => s.id !== id) })
      attached.delete(id)
      // 装着这条会话的分片与标签一起收掉
      const chats = { ...get().chats }
      for (const [key, shard] of Object.entries(chats)) {
        if (shard.ctx.sessionId === id) delete chats[key]
      }
      set({ chats })
      const windowStore = useWindowStore.getState()
      for (const [tabId, tab] of Object.entries(windowStore.panes.tabs)) {
        if (tab.sessionId === id || tabId === chatTabId(id)) windowStore.closeTab(tabId)
      }
    },

    async selectAgent(key, agentId) {
      const shard = get().chats[key]
      const sessionId = shard?.ctx.sessionId
      if (shard === undefined || sessionId === undefined || sessionId === null) return
      if (agentId === shard.selectedAgent) return
      set({ chats: patchShard(get().chats, key, (s) => ({ unread: { ...s.unread, [agentId]: 0 } })) })
      // 上一个选中成员的事件流不再看：退掉，别让它挂到连接关闭
      if (shard.selectedAgent !== 'main') await unsubscribeAgent(sessionId, shard.selectedAgent).catch(() => {})
      const snapshot = await subscribeAgent(sessionId, agentId).catch(() => null)
      if (snapshot !== null) set({ chats: withAgentSnapshot(get().chats, key, sessionId, agentId, snapshot) })
    },

    async send(key, text) {
      const shard = get().chats[key]
      const trimmed = text.trim()
      if (shard === undefined || shard.ctx.streaming || !trimmed) return
      // 空白对话：第一句话在这里把会话建出来，之前它只是界面上的一块空地
      if (!shard.ctx.sessionId) {
        const folder = shard.pendingFolder
        // 没点过「新建对话」的空白地（比如会话都删光了）没有归属：不替用户猜一个文件夹
        if (folder === null) return
        try {
          const { sessionId } = await createSession({
            folder,
            model: shard.model || undefined,
            thinking: thinkingToRpc(shard.thinking) ?? undefined,
          })
          // 先订阅再发：daemon 的事件只投给订阅过的连接。这个标签此刻正挂着它，记账
          await subscribeSession(sessionId, { resume: false })
          attached.set(sessionId, Math.max(1, attached.get(sessionId) ?? 0))
          set({
            chats: patchShard(get().chats, key, (s) => ({
              ctx: { ...s.ctx, sessionId },
              blankRequested: false,
              pendingFolder: null,
            })),
          })
          // 标签绑定会话：id 不动（分片按它存着），把 sessionId 与标题填上
          const windowStore = useWindowStore.getState()
          if (windowStore.panes.tabs[key] !== undefined) {
            const title = windowStore.panes.tabs[key].title || '新对话'
            windowStore.bindTab(key, sessionId, title)
          }
          void get().refreshSessions()
        } catch (e) {
          console.error('[agent] create session', e)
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
        if (current.selectedAgent === 'main') {
          await sendMessage(sessionId, trimmed)
        } else {
          await sendSubAgentMessage(sessionId, current.selectedAgent, trimmed)
        }
      } catch (e) {
        console.error('[agent] send', e)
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
      const sessionId = shard?.ctx.sessionId
      if (shard === undefined || sessionId === undefined || sessionId === null) return
      if (shard.selectedAgent === 'main') {
        await abortSession(sessionId).catch(() => {})
      } else {
        await cancelAgent(sessionId, shard.selectedAgent).catch(() => {})
      }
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
