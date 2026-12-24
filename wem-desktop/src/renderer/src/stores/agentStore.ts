/**
 * agentStore — 文件夹对话（● 标签）的会话状态
 *
 * 状态按会话分片存：`chats[分片键]`，分片键是开这条对话的标签的 id（`chat:<会话 id>`，
 * 还没建会话的空白对话是 `chat:new:…`）——窗口区能同时开多个会话标签，每块分片是它自己的
 * ctx / 模型 / 成员 / 任务 / 未读，互不干扰（stores/chat 的 shard 纯函数定规则）。
 *
 * 订阅按标签记（stores/chat/subscriptions 的订阅簿）：标签挂上（attach）登记，卸下（detach）
 * 按登记退；同一条会话被几个标签挂着有计数，0→1 才订、1→0 才退。快照回来时回填给此刻还挂着
 * 这条会话的所有主视图标签，第二块起不再另发订阅，直接镜像已有分片的现状。事件只投给订阅过
 * 的连接，按事件自带的 session_id 写进装着那条会话的分片（applyShardEvent），不认「此刻看着谁」。
 *
 * 与全局助手（assistantStore）完全解耦：本店只管绑定文件夹的会话；助手会话（folder NULL）
 * 不在本店视野内（列表过滤掉）。共享的纯领域内核与两店一样的动作都在 stores/chat。
 */

import { create } from 'zustand'
import { wsClient } from '@/api/wsClient'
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
  isSessionGone,
} from '@/api/agent'
import type { AgentErrorNotification } from '@/api/generated/AgentErrorNotification'
import type { SessionSummary } from '@/api/generated/SessionSummary'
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
import {
  type ChatControls,
  type ChatShard,
  type Entry,
  applyEvent,
  applyShardEvent,
  chatControls,
  createTabSubscriptions,
  emptyContext,
  emptyShard,
  entriesOf,
  errorToEvent,
  fillEmptyModel,
  isRunActive,
  localEntryId,
  markSessionGone,
  patchShard,
  patchShardsOfSession,
  removeShardsOfSession,
  shardFromSnapshot,
  thinkingToRpc,
  createSessionSubscriptions,
} from '@/stores/chat'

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
  /** 断线重连后把还挂着会话的标签重新订一遍 */
  resubscribe(): Promise<void>
  destroySession(id: string): Promise<void>
  selectAgent(key: string, agentId: string): Promise<void>
  send(key: string, text: string): Promise<void>
  abort(key: string): Promise<void>
}

/** init 单例守卫：面板每次挂载都调 init()，事件处理只注册一次 */
let initialized = false

/**
 * 按会话快照重建挂着它的那些主视图分片（订阅回来 / 断线补不上时）：回到主 agent，
 * 空白对话的归属清掉，别的分片引用原样不动。
 */
function withSessionSnapshot(
  chats: Record<string, ChatShard>,
  tabs: string[],
  sessionId: string,
  snapshot: SessionSnapshot,
): Record<string, ChatShard> {
  let next = chats
  for (const key of tabs) {
    if (next[key] === undefined) continue
    next = patchShard(next, key, (shard) => ({
      ...shardFromSnapshot(shard, sessionId, snapshot),
      selectedAgent: 'main',
      blankRequested: false,
      pendingFolder: null,
    }))
  }
  return next
}

/** 按一个成员的快照重建一块分片（选中成员 / 成员流重订时）；streaming 同样从运行态推出来 */
function withAgentSnapshot(
  chats: Record<string, ChatShard>,
  key: string,
  sessionId: string,
  agentId: string,
  snapshot: AgentSnapshotView,
): Record<string, ChatShard> {
  return patchShard(chats, key, (shard) => {
    const running = isRunActive(snapshot.run_state)
    return {
      ctx: {
        ...emptyContext(),
        sessionId,
        entries: entriesOf(snapshot.history),
        streaming: running,
        activity: running ? shard.ctx.activity : null,
        pendingApproval: snapshot.pending_approval
          ? {
              approvalId: snapshot.pending_approval.approval_id,
              toolName: snapshot.pending_approval.tool_name,
              message: snapshot.pending_approval.message,
            }
          : null,
        pendingQuestions: snapshot.pending_question?.questions ?? [],
      },
      selectedAgent: agentId,
    }
  })
}

/** 离开一条会话：停掉 daemon 侧为这条连接转发的它的流。选中成员不是主 agent 时它另有一条，一并退 */
async function unsubscribeForSession(sessionId: string, selectedAgent: string): Promise<void> {
  if (selectedAgent !== 'main') await unsubscribeAgent(sessionId, selectedAgent).catch(() => {})
  await unsubscribeSession(sessionId).catch(() => {})
}

export const useAgentStore = create<AgentStore>((set, get) => {
  const host = {
    shard: (key: string): ChatShard | undefined => get().chats[key],
    patch: (key: string, next: Partial<ChatShard>): void =>
      set({ chats: patchShard(get().chats, key, () => next) }),
  }

  /** 快照回填适配：只回填主视图且分片还在的标签；会话已删时记一句并解开流式发送锁 */
  const applyMain = (tabs: string[], sessionId: string, snapshot: SessionSnapshot | null): boolean => {
    if (snapshot === null) {
      set({ chats: markSessionGone(get().chats, sessionId) })
      return false
    }
    const mainTabs = tabs.filter(
      (key) => get().chats[key] !== undefined && (get().chats[key]?.selectedAgent ?? 'main') === 'main',
    )
    if (mainTabs.length === 0) return false
    set({ chats: withSessionSnapshot(get().chats, mainTabs, sessionId, snapshot) })
    return true
  }

  /** 1→0（退订微任务里）：退 daemon 侧的成员流与会话订阅（在途 token 由会话簿先作废） */
  const releaseSubscription = (sessionId: string): void => {
    // 标签都卸下了，分片还在：成员流按最后选中的那位退（旧行为，选主 agent 时没有成员流）
    const shard = Object.values(get().chats).find((candidate) => candidate.ctx.sessionId === sessionId)
    void unsubscribeForSession(sessionId, shard?.selectedAgent ?? 'main')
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
    void subscriptions.subscribeInto(sessionId, applyMain)
  }

  function stopSessionSubscription(sessionId: string): void {
    subscriptions.unsubscribe(sessionId)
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
      // 连接上的事先定好再去等建连：连接可能是 main.tsx 先建起来的，
      // 等到 await 回来才登记就收不到那一次 onOpen（补拉与重订会永远不跑）
      let opened = false
      wsClient.onOpen(() => {
        opened = true
        // 连上之前发出的 sessions.list 会被「WS 未连接」拒掉：每次连上都补拉一遍
        void get().refreshSessions()
        // 每次连上（含第一次与断线重连）都把挂着的会话补订一遍：旧的订阅跟着旧连接销毁
        void get().resubscribe()
      })
      // 事件只投给订阅过的连接；按事件自带的 session_id 写进装着那条会话的分片
      wsClient.onNotification(rpcNotifications.agent_event, (raw) => {
        const n = raw as AgentStreamEvent
        rememberEvent(n)
        set({ chats: applyShardEvent(get().chats, n) })
      })
      wsClient.onNotification(rpcNotifications.session_metadata, (raw) => {
        const n = raw as SessionMetadataNotification
        set({
          chats: patchShardsOfSession(get().chats, n.session_id, () => ({
            agents: [n.roster.main_agent, ...n.roster.sub_agents],
            tasks: n.roster.tasks,
          })),
        })
      })
      wsClient.onNotification(rpcNotifications.agent_error, (raw) => {
        const n = raw as AgentErrorNotification
        set({
          chats: patchShardsOfSession(get().chats, n.session_id, (shard) => ({
            ctx: applyEvent(shard.ctx, errorToEvent(n)),
          })),
        })
      })
      // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
      await wsClient.connect().catch(() => {})
      // 已经开着的连接不会再发一次打开（我们登记晚于那次打开）：自己补一遍，失败就等下一次 onOpen
      if (!opened) {
        void get().refreshSessions()
        void get().resubscribe()
      }
      await useModelStore.getState().init()
      // 还没定模型的分片（空白对话）用默认模型
      set({ chats: fillEmptyModel(get().chats, useModelStore.getState().defaultModel) })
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
      // 已经挂着这条会话（重复挂、或 send() 建会话后由它挂上）：不重订、不记账
      if (book.sessionOf(tabKey) === sessionId) return
      const peers = book.tabsOf(sessionId).filter((key) => key !== tabKey && get().chats[key] !== undefined)
      book.attach(tabKey, sessionId)
      if (peers.length > 0) {
        // 第二块起不再发订阅：把已挂着同一会话的那块现状镜像过来，不再空白；
        // 之后的事件与快照按 session_id 写给每块
        const source = get().chats[peers[0]]
        if (source !== undefined) {
          set({
            chats: patchShard(get().chats, tabKey, (shard) => ({
              ...source,
              blankRequested: false,
              pendingFolder: null,
              // 每块自己的界面态跟本块
              thinking: shard.thinking,
              unread: shard.unread,
              selectedAgent: shard.selectedAgent,
            })),
          })
        }
        return
      }
      // 订阅簿在 0→1 时会同步起订阅；同拍撤回退订沿用上一轮，这里 await 同一趟
      await subscriptions.subscribeInto(sessionId, applyMain)
    },

    detach(tabKey) {
      // 按登记退，不从分片 ctx 反读：快照还没回来时 ctx.sessionId 是 null，按它会漏账
      book.detach(tabKey)
    },

    async resubscribe() {
      // 主会话订阅交给会话簿：按会话分组补订，gone 判定、忘订阅与记一句都在簿里
      const mainEntries = book
        .entries()
        .filter(([key]) => (get().chats[key]?.selectedAgent ?? 'main') === 'main')
      await subscriptions.resubscribe(mainEntries)

      // 不是主 agent 的选中标签另有一条成员流：按会话+成员分组补订，续不上快照时重建
      const bySessionAgent = new Map<string, Map<string, string[]>>()
      for (const [key, sessionId] of book.entries()) {
        const agentId = get().chats[key]?.selectedAgent ?? 'main'
        if (agentId === 'main') continue
        const byAgent = bySessionAgent.get(sessionId) ?? new Map<string, string[]>()
        const keys = byAgent.get(agentId) ?? []
        keys.push(key)
        byAgent.set(agentId, keys)
        bySessionAgent.set(sessionId, byAgent)
      }
      for (const [sessionId, byAgent] of bySessionAgent) {
        for (const [agentId, agentKeys] of byAgent) {
          try {
            const snapshot = await subscribeAgent(sessionId, agentId)
            if (snapshot.resumed_from != null) continue
            for (const key of agentKeys) {
              if (!book.tabsOf(sessionId).includes(key)) continue
              if ((get().chats[key]?.selectedAgent ?? 'main') !== agentId) continue
              set({ chats: withAgentSnapshot(get().chats, key, sessionId, agentId, snapshot) })
            }
          } catch (e) {
            if (isSessionGone(e)) {
              subscriptions.dropGone(sessionId)
              break
            }
            console.error('[agent] resubscribe', e)
          }
        }
      }
    },

    async destroySession(id) {
      await destroySession(id).catch(() => {})
      set({ sessions: get().sessions.filter((s) => s.id !== id) })
      subscriptions.dropGone(id)
      // 装着这条会话的分片与标签一起收掉
      set({ chats: removeShardsOfSession(get().chats, id) })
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
        let sessionId: string
        try {
          const created = await createSession({
            folder,
            model: shard.model || undefined,
            thinking: thinkingToRpc(shard.thinking) ?? undefined,
          })
          sessionId = created.sessionId
        } catch (e) {
          console.error('[agent] create session', e)
          return
        }
        // 这个标签此刻起挂在这条新会话上（0→1 订阅）；等快照落进分片，再接乐观条目
        book.attach(key, sessionId)
        if (!(await subscriptions.subscribeInto(sessionId, applyMain))) return
        // 标签绑定会话：id 不动（分片按它存着），把 sessionId 与标题填上
        const windowStore = useWindowStore.getState()
        if (windowStore.panes.tabs[key] !== undefined) {
          const title = windowStore.panes.tabs[key].title || '新对话'
          windowStore.bindTab(key, sessionId, title)
        }
        void get().refreshSessions()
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
