/**
 * 对话分片（node --test 跑，纯函数 + 假事件流）
 *
 * 两个会话各开一个标签：它们的分片互不污染——A 的事件只改 A 的分片，B 原样不动。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { emptyContext } from './entry.ts'
import {
  applyShardEvent,
  emptyShard,
  fillEmptyModel,
  findShardKey,
  patchShard,
  patchShardsOfSession,
  removeShardsOfSession,
  type ChatShard,
} from './shard.ts'

function chatsWithTwo(): Record<string, ChatShard> {
  return {
    'chat:sa': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:sb': { ...emptyShard('/w/b'), ctx: { ...emptyContext(), sessionId: 'sb' } },
  }
}

test('事件按自带的 session_id 写进对应分片：A 的事件不改 B，B 的分片引用原样不动', () => {
  const chats = chatsWithTwo()
  const next = applyShardEvent(chats, { session_id: 'sa', agent_id: 'main', event: { type: 'text_delta', text: '甲' } })
  assert.notEqual(next, chats)
  assert.equal(next['chat:sb'], chats['chat:sb'], 'B 的分片不被碰')
  assert.notEqual(next['chat:sa'], chats['chat:sa'], 'A 的分片换了新的')
  assert.equal(next['chat:sa'].ctx.entries.length, 1)
  assert.equal(chats['chat:sa'].ctx.entries.length, 0, '原对象不改')
  assert.equal(next['chat:sb'].ctx.entries.length, 0)
})

test('没开在任何标签里的会话来的事件直接丢；本会话别的成员只记未读', () => {
  const chats = chatsWithTwo()
  assert.equal(applyShardEvent(chats, { session_id: 'sz', agent_id: 'main', event: { type: 'text_delta', text: '幽灵' } }), chats)
  const other = applyShardEvent(chats, { session_id: 'sa', agent_id: 'reviewer', event: { type: 'text_delta', text: '旁听' } })
  assert.deepEqual(other['chat:sa'].unread, { reviewer: 1 })
  assert.equal(other['chat:sa'].ctx.entries.length, 0)
  assert.equal(other['chat:sb'], chats['chat:sb'])
})

test('findShardKey 按分片自己的 ctx.sessionId 找；patchShard 换一块，别的分片原样', () => {
  const chats = chatsWithTwo()
  assert.equal(findShardKey(chats, 'sa'), 'chat:sa')
  assert.equal(findShardKey(chats, 'sb'), 'chat:sb')
  assert.equal(findShardKey(chats, 'sz'), null)
  const patched = patchShard(chats, 'chat:sb', () => ({ selectedAgent: 'reviewer' }))
  assert.equal(patched['chat:sa'], chats['chat:sa'])
  assert.equal(patched['chat:sb'].selectedAgent, 'reviewer')
  assert.equal(patchShard(chats, 'nope', () => ({ model: 'x' })), chats, '不存在的分片不动')
})

test('同一条会话开在两个标签里：两块分片都跟着事件走，互不干扰', () => {
  const chats: Record<string, ChatShard> = {
    'chat:sa': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:new:1': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:sb': { ...emptyShard('/w/b'), ctx: { ...emptyContext(), sessionId: 'sb' } },
  }
  const next = applyShardEvent(chats, { session_id: 'sa', agent_id: 'main', event: { type: 'text_delta', text: '甲' } })
  assert.equal(next['chat:sa'].ctx.entries.length, 1)
  assert.equal(next['chat:new:1'].ctx.entries.length, 1)
  assert.equal(next['chat:sb'], chats['chat:sb'])
})

test('按会话改分片：装着它的每块都改、别的分片引用原样；会话没开着原样返回同一份', () => {
  const chats: Record<string, ChatShard> = {
    'chat:sa': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:new:1': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:sb': { ...emptyShard('/w/b'), ctx: { ...emptyContext(), sessionId: 'sb' } },
  }
  const next = patchShardsOfSession(chats, 'sa', () => ({ selectedAgent: 'reviewer' }))
  assert.equal(next['chat:sa'].selectedAgent, 'reviewer')
  assert.equal(next['chat:new:1'].selectedAgent, 'reviewer')
  assert.equal(next['chat:sb'], chats['chat:sb'], 'B 的分片不被碰')
  assert.equal(next['chat:sa'].ctx, chats['chat:sa'].ctx, '没让改的字段原样留着')
  assert.equal(patchShardsOfSession(chats, 'sz', () => ({ selectedAgent: 'reviewer' })), chats)
})

test('收分片按会话 id 找：两块装着它的都收掉，别的分片留着', () => {
  const chats: Record<string, ChatShard> = {
    'chat:sa': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:new:1': { ...emptyShard('/w/a'), ctx: { ...emptyContext(), sessionId: 'sa' } },
    'chat:sb': { ...emptyShard('/w/b'), ctx: { ...emptyContext(), sessionId: 'sb' } },
  }
  const next = removeShardsOfSession(chats, 'sa')
  assert.deepEqual(Object.keys(next), ['chat:sb'])
  assert.equal(next['chat:sb'], chats['chat:sb'])
  assert.equal(Object.keys(chats).length, 3, '原对象不改')
})

test('空白对话的分片补上默认模型；已有模型的分片原样（引用不变）', () => {
  const chats: Record<string, ChatShard> = {
    'chat:new:1': { ...emptyShard('/w/a', true), ctx: { ...emptyContext() } },
    'chat:sa': { ...emptyShard('/w/a'), model: 'deepseek-chat', ctx: { ...emptyContext(), sessionId: 'sa' } },
  }
  const next = fillEmptyModel(chats, 'deepseek-chat')
  assert.equal(next['chat:new:1'].model, 'deepseek-chat')
  assert.equal(next['chat:sa'], chats['chat:sa'])
  assert.equal(fillEmptyModel(next, 'deepseek-chat'), next, '都定了模型就不再换表')
})