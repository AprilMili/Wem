/**
 * 对话分片 — 一条会话一块状态，键是开它的那个标签的 id
 *
 * 窗口区能同时开多个会话标签，所以 store 里不能只有一个 ctx：每个标签一块分片
 * （ctx、模型、思考档位、成员、任务、未读、空白对话的归属文件夹），事件按它自带的
 * session_id 找到所属分片再写（applyShardEvent），找不到就丢——A 的事件绝不会写进 B。
 * 纯函数与类型，node --test 里直接验；两个 store（agentStore / assistantStore）共用这一份。
 */

import type { AgentEvent } from '@/api/generated/AgentEvent'
import type { AgentRunStateView } from '@/api/generated/AgentRunStateView'
import type { RosterEntryView } from '@/api/generated/RosterEntryView'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'
import { emptyContext, localEntryId, type SessionContext } from './entry.ts'
import { applyEvent } from './events.ts'
import { entriesOf } from './history.ts'
import type { ThinkingLevel } from './thinking.ts'

export interface ChatShard {
  ctx: SessionContext
  model: string
  thinking: ThinkingLevel
  agents: RosterEntryView[]
  /** 后台任务行（roster.tasks 的投影） */
  tasks: RosterEntryView[]
  /** 没选中的成员来了多少新事件（chip 上的计数）；选中即清零 */
  unread: Record<string, number>
  selectedAgent: string
  /** 空白对话是点名要的（第一句话发出前不许被别的会话顶替） */
  blankRequested: boolean
  /** 空白对话要归的文件夹：第一句话发出时建会话就用它 */
  pendingFolder: string | null
  /** 输入框里还没发出去的草稿：跟着会话走，切走到别的标签再切回来还在 */
  draft: string
}

export function emptyShard(folder: string | null = null, blank = false): ChatShard {
  return {
    ctx: emptyContext(),
    model: '',
    thinking: 'default',
    agents: [],
    tasks: [],
    unread: {},
    selectedAgent: 'main',
    blankRequested: blank,
    pendingFolder: folder,
    draft: '',
  }
}

/** 哪块分片装着这条会话（按分片自己的 ctx.sessionId 找）；没有返回 null */
export function findShardKey(chats: Record<string, ChatShard>, sessionId: string): string | null {
  for (const [key, shard] of Object.entries(chats)) {
    if (shard.ctx.sessionId === sessionId) return key
  }
  return null
}

/** 换一块分片：给它的某几个字段打补丁，别的分片（引用）原样不动 */
export function patchShard(
  chats: Record<string, ChatShard>,
  key: string,
  patch: (shard: ChatShard) => Partial<ChatShard>,
): Record<string, ChatShard> {
  const shard = chats[key]
  if (shard === undefined) return chats
  return { ...chats, [key]: { ...shard, ...patch(shard) } }
}

export interface ShardEvent {
  session_id: string
  agent_id: string
  event: AgentEvent
}

/**
 * 给装着这条会话的每块分片打补丁（同一条会话可能开着几个标签，每块都要变）。
 * 一块都对不上（那条会话没开着）就原样返回同一份。
 */
export function patchShardsOfSession(
  chats: Record<string, ChatShard>,
  sessionId: string,
  patch: (shard: ChatShard) => Partial<ChatShard>,
): Record<string, ChatShard> {
  let next = chats
  for (const [key, shard] of Object.entries(chats)) {
    if (shard.ctx.sessionId !== sessionId) continue
    next = { ...next, [key]: { ...shard, ...patch(shard) } }
  }
  return next
}

/** 收掉装着这条会话的分片（销毁会话时） */
export function removeShardsOfSession(
  chats: Record<string, ChatShard>,
  sessionId: string,
): Record<string, ChatShard> {
  const next = { ...chats }
  for (const [key, shard] of Object.entries(chats)) {
    if (shard.ctx.sessionId === sessionId) delete next[key]
  }
  return next
}

/** 会话已经不在了（订阅回 -32001）：挂着它的每块分片记一句，解开流式发送锁 */
export function markSessionGone(chats: Record<string, ChatShard>, sessionId: string): Record<string, ChatShard> {
  return patchShardsOfSession(chats, sessionId, (shard) => ({
    ctx: {
      ...shard.ctx,
      streaming: false,
      activity: null,
      entries: [
        ...shard.ctx.entries,
        { kind: 'notice', id: localEntryId(shard.ctx.entries), text: '这条会话已经不在了' },
      ],
    },
  }))
}

/** 还没定模型的分片（空白对话）用默认模型；都定了原样返回同一份 */
export function fillEmptyModel(
  chats: Record<string, ChatShard>,
  defaultModel: string,
): Record<string, ChatShard> {
  let next = chats
  for (const [key, shard] of Object.entries(chats)) {
    if (shard.model === '') next = { ...next, [key]: { ...shard, model: defaultModel } }
  }
  return next
}

/** run_state 有在跑的轮次：running 在干、waiting_for_user 等审批/回答；其余（idle/settled/error/null）没在跑 */
export function isRunActive(runState: AgentRunStateView | null): boolean {
  return runState === 'running' || runState === 'waiting_for_user'
}

/**
 * 一条会话快照落成一块分片的公有那份（会话 id、消息行、运行态、待办、模型、名册与任务行）。
 * 两个 store 共用；各自再补自己的字段（助手没有空白对话、文件夹对话选中回到主 agent）。
 * streaming 由快照里的 run_state 推出来：订阅回来时正在跑的一轮不能被当成空闲；
 * 状态行（activity）没有快照字段，还在跑就沿用旧文案，跑完了清掉。
 */
export function shardFromSnapshot(
  shard: ChatShard,
  sessionId: string,
  snapshot: SessionSnapshot,
): ChatShard {
  const agent = snapshot.main_agent
  const running = isRunActive(agent.run_state)
  return {
    ...shard,
    ctx: {
      ...emptyContext(),
      sessionId,
      entries: entriesOf(agent.history),
      streaming: running,
      activity: running ? shard.ctx.activity : null,
      pendingApproval: agent.pending_approval
        ? {
            approvalId: agent.pending_approval.approval_id,
            toolName: agent.pending_approval.tool_name,
            message: agent.pending_approval.message,
          }
        : null,
      pendingQuestions: agent.pending_question?.questions ?? [],
    },
    model: agent.config.model || shard.model,
    agents: [snapshot.roster.main_agent, ...snapshot.roster.sub_agents],
    tasks: snapshot.roster.tasks,
  }
}

/**
 * 一条 agent 事件写进装着这条会话的分片（按事件自带的 session_id 找，不认「此刻看着谁」）。
 * 同一条会话可能开在两个标签里：每块都写。一块都对不上就原样返回（那条会话没开着）。
 * 选中的成员不是它，只记一笔未读。
 */
export function applyShardEvent(chats: Record<string, ChatShard>, incoming: ShardEvent): Record<string, ChatShard> {
  return patchShardsOfSession(chats, incoming.session_id, (shard) =>
    incoming.agent_id === shard.selectedAgent
      ? { ctx: applyEvent(shard.ctx, incoming.event) }
      : { unread: { ...shard.unread, [incoming.agent_id]: (shard.unread[incoming.agent_id] ?? 0) + 1 } },
  )
}