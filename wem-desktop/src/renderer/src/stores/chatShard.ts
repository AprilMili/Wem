/**
 * 对话分片 — 一条会话一块状态，键是开它的那个标签的 id
 *
 * 窗口区能同时开多个会话标签，所以 store 里不能只有一个 ctx：每个标签一块分片
 * （ctx、模型、思考档位、成员、任务、未读、空白对话的归属文件夹），事件按它自带的
 * session_id 找到所属分片再写（applyShardEvent），找不到就丢——A 的事件绝不会写进 B。
 * 纯函数与类型，node --test 里直接验；两个 store（agentStore / assistantStore）共用这一份。
 */

import type { AgentEvent } from '../api/generated/AgentEvent'
import type { RosterEntryView } from '../api/generated/RosterEntryView'
import { type SessionContext, type ThinkingLevel, applyEvent, emptyContext } from './chat-kit.ts'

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
 * 一条 agent 事件写进装着这条会话的分片（按事件自带的 session_id 找，不认「此刻看着谁」）。
 * 同一条会话可能开在两个标签里：每块都写。一块都对不上就原样返回（那条会话没开着）。
 * 选中的成员不是它，只记一笔未读。
 */
export function applyShardEvent(chats: Record<string, ChatShard>, incoming: ShardEvent): Record<string, ChatShard> {
  let next = chats
  for (const [key, shard] of Object.entries(chats)) {
    if (shard.ctx.sessionId !== incoming.session_id) continue
    next = {
      ...next,
      [key]:
        incoming.agent_id === shard.selectedAgent
          ? { ...shard, ctx: applyEvent(shard.ctx, incoming.event) }
          : { ...shard, unread: { ...shard.unread, [incoming.agent_id]: (shard.unread[incoming.agent_id] ?? 0) + 1 } },
    }
  }
  return next
}
