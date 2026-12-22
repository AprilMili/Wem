/**
 * 事件归约的单元测试（node --test 跑，不碰 DOM / 不碰 store）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { emptyContext, type Entry } from './entry.ts'
import { applyEvent } from './events.ts'
import type { AgentEvent } from '../../api/generated/AgentEvent.ts'

function liveEntries(events: AgentEvent[]): Entry[] {
  return events.reduce((ctx, event) => applyEvent(ctx, event), emptyContext()).entries
}

test('实时流把 is_error 当判决，不从文案前缀猜', () => {
  const entries = liveEntries([
    { type: 'tool_call_begin', id: 'toolu_3', name: 'shell_exec', args: { cmd: 'false' } },
    { type: 'tool_call_end', id: 'toolu_3', result_summary: 'boom', summary: '', is_error: true },
  ])
  const tool = entries[0]
  assert.ok(tool?.kind === 'tool')
  assert.equal(tool.status, 'error')
})

test('实时流的新条目身份不依赖模块级计数器：两个上下文各自从同一点开始', () => {
  const first = liveEntries([{ type: 'text_delta', text: '甲' }])
  const second = liveEntries([{ type: 'text_delta', text: '乙' }])
  assert.deepEqual(
    first.map((entry) => entry.id),
    second.map((entry) => entry.id),
  )
})

test('流式追加只换最后一条：其余条目保持同一对象（EntryView 的 memo 靠它）', () => {
  const user: Entry = { kind: 'user', id: 'l0', blocks: [{ kind: 'text', text: '读一下 README' }] }
  const seeded = { ...emptyContext(), entries: [...liveEntries([{ type: 'text_delta', text: '甲' }])] }
  const withUser = { ...seeded, entries: [user, ...seeded.entries] }

  const streaming = applyEvent(withUser, { type: 'text_delta', text: '乙' })
  assert.equal(streaming.entries[0], user, '用户行不该换身份')
  assert.notEqual(streaming.entries[1], withUser.entries[1], '正在流的那条要换')

  // 工具结果回来时只换工具行：同一条 assistant 不回炉，历史正文不重解析
  const called = applyEvent(streaming, {
    type: 'tool_call_begin',
    id: 'toolu_1',
    name: 'read_file',
    args: {},
  })
  const settled = applyEvent(called, {
    type: 'tool_call_end',
    id: 'toolu_1',
    result_summary: 'ok',
    summary: '',
    is_error: false,
  })
  assert.equal(settled.entries[0], called.entries[0])
  assert.equal(settled.entries[1], called.entries[1])
  assert.notEqual(settled.entries[2], called.entries[2])
})

test('retry 事件在状态行说明第几次重试、等多久、原因；成功后的增量结束它', () => {
  const retried = applyEvent(emptyContext(), {
    type: 'retry',
    attempt: 2,
    max_attempts: 5,
    delay_ms: 4000,
    reason: 'API error (status 503)',
  })
  assert.match(retried.activity ?? '', /2\/5/)
  assert.match(retried.activity ?? '', /4s/)
  assert.match(retried.activity ?? '', /503/)

  // 队列记账不是重试的结果：不擦状态行
  const queued = applyEvent(retried, {
    type: 'input_queued',
    id: 'q1',
    text: '补充一句',
    source: { type: 'user' },
    delivery: 'follow_up',
  })
  assert.equal(queued.activity, retried.activity)

  // 成功后的第一个增量把重试提示换掉
  const answered = applyEvent(queued, { type: 'text_delta', text: '好' })
  assert.equal(answered.activity, null)
})

test('phase_changed 只展示取消中：其余阶段没有状态行的位置', () => {
  const cancelling = applyEvent(emptyContext(), { type: 'phase_changed', phase: 'cancelling' })
  assert.equal(cancelling.activity, '取消中…')

  for (const phase of [
    'initializing',
    'preparing_step',
    'streaming_model',
    'executing_tools',
    'completed',
    'cancelled',
    'failed',
  ] as const) {
    const next = applyEvent(emptyContext(), { type: 'phase_changed', phase })
    assert.equal(next.activity, null, `${phase} 不写状态行`)
  }
})