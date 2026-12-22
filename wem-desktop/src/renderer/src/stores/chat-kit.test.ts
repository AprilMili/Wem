/**
 * 对话归约的单元测试（node --test 跑，不碰 DOM / 不碰 store）
 *
 * 三条要守住的：块不丢（思考/图片/未知块）、历史与实时走同一套归约、
 * key 取自协议身份（重建多少次都一样）。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { applyEvent, emptyContext, entriesOf, readinessLine, type Entry } from './chat-kit.ts'
import type { AgentEvent } from '../api/generated/AgentEvent.ts'
import type { AgentHistoryPageView } from '../api/generated/AgentHistoryPageView.ts'
import type { ContentBlockView } from '../api/generated/ContentBlockView.ts'
import type { MessageView } from '../api/generated/MessageView.ts'

/** 造一条协议消息：sender 决定归到谁，kind 决定语义类别 */
function message(
  kind: 'user' | 'assistant',
  content: ContentBlockView[],
): MessageView {
  return {
    sender: kind === 'assistant' ? 'wem' : 'user',
    kind,
    content,
    created_at_ms: 0,
  }
}

/** 一段「助手想了、说了、调了 read_file，结果回来」的完整历史 */
function readFileHistory(): AgentHistoryPageView {
  return {
    next_cursor: null,
    entries: [
      { type: 'message', seq: 1, message: message('user', [{ type: 'text', text: '读一下 README' }]) },
      {
        type: 'message',
        seq: 2,
        message: message('assistant', [
          { type: 'thinking', text: '先找到文件', signature: null },
          { type: 'text', text: '我来看看' },
          { type: 'tool_use', id: 'toolu_1', name: 'read_file', input: { path: 'README.md' } },
        ]),
      },
      {
        type: 'message',
        seq: 3,
        message: message('user', [
          {
            type: 'tool_result',
            tool_use_id: 'toolu_1',
            content: [{ type: 'text', text: '# Wem' }],
            is_error: false,
            artifact: null,
            task_id: null,
          },
        ]),
      },
    ],
  }
}

/** 同一件事的实时事件序列 */
const READ_FILE_EVENTS: AgentEvent[] = [
  { type: 'thinking_delta', text: '先找到文件' },
  { type: 'text_delta', text: '我来看看' },
  { type: 'tool_call_begin', id: 'toolu_1', name: 'read_file', args: { path: 'README.md' } },
  {
    type: 'tool_call_end',
    id: 'toolu_1',
    result_summary: '# Wem',
    summary: '',
    is_error: false,
  },
]

function liveEntries(events: AgentEvent[]): Entry[] {
  return events.reduce((ctx, event) => applyEvent(ctx, event), emptyContext()).entries
}

/**
 * 抹掉两类「本来就该不同」的东西：本地行的 id（实时流没有协议身份）与
 * 思考时长（实时流按 Date.now 结算）。剩下的必须逐字相等。
 */
function comparable(entries: Entry[]): unknown[] {
  return entries.map((entry) => {
    switch (entry.kind) {
      case 'user':
        return { kind: entry.kind, blocks: entry.blocks }
      case 'assistant':
        return { kind: entry.kind, blocks: entry.blocks }
      case 'tool':
        return {
          kind: entry.kind,
          name: entry.name,
          argsSummary: entry.argsSummary,
          status: entry.status,
          result: entry.result,
          artifact: entry.artifact,
        }
      case 'notice':
        return { kind: entry.kind, text: entry.text }
      case 'error':
        return { kind: entry.kind, message: entry.message }
    }
  })
}

test('一条 assistant 消息是一条条目：思考、正文、工具引用按原顺序落在块里', () => {
  const entries = entriesOf(readFileHistory())
  assert.deepEqual(
    entries.map((entry) => entry.kind),
    ['user', 'assistant', 'tool'],
  )
  const assistant = entries[1]
  assert.ok(assistant?.kind === 'assistant')
  assert.deepEqual(
    assistant.blocks.map((block) => block.kind),
    ['thinking', 'text', 'tool-ref'],
  )
  // 思考正文没被吞成空串
  const thinking = assistant.blocks[0]
  assert.ok(thinking?.kind === 'thinking')
  assert.equal(thinking.text, '先找到文件')
})

test('工具是自己一行：结果、状态、落盘引用都在它身上，不在正文里', () => {
  const entries = entriesOf(readFileHistory())
  const tool = entries[2]
  assert.ok(tool?.kind === 'tool')
  assert.equal(tool.id, 'toolu_1')
  assert.equal(tool.status, 'done')
  assert.deepEqual(tool.result, [{ kind: 'text', text: '# Wem' }])
  assert.equal(tool.artifact, null)
})

test('只有工具调用的助手消息不留空行（那行由工具卡片自己占）', () => {
  const page: AgentHistoryPageView = {
    next_cursor: null,
    entries: [
      {
        type: 'message',
        seq: 7,
        message: message('assistant', [
          { type: 'tool_use', id: 'toolu_9', name: 'shell_exec', input: { cmd: 'ls' } },
        ]),
      },
    ],
  }
  assert.deepEqual(entriesOf(page).map((entry) => entry.kind), ['tool'])
})

test('不认识的块保留成 raw：有东西发生过，就不能静默少一段', () => {
  const page: AgentHistoryPageView = {
    next_cursor: null,
    entries: [
      {
        type: 'message',
        seq: 4,
        message: message('assistant', [
          { type: 'video', url: 'https://example.com/a.mp4' } as unknown as ContentBlockView,
        ]),
      },
    ],
  }
  const entry = entriesOf(page)[0]
  assert.ok(entry?.kind === 'assistant')
  const raw = entry.blocks[0]
  assert.ok(raw?.kind === 'raw')
  assert.equal(raw.blockType, 'video')
  assert.match(raw.json, /example\.com/)
})

test('图片块是占位卡的数据（保留路径），不是写进正文的一行字', () => {
  const page: AgentHistoryPageView = {
    next_cursor: null,
    entries: [
      {
        type: 'message',
        seq: 5,
        message: message('user', [
          { type: 'text', text: '看这张' },
          { type: 'image', path: 'C:/shot/a.png' },
        ]),
      },
    ],
  }
  const entry = entriesOf(page)[0]
  assert.ok(entry?.kind === 'user')
  assert.deepEqual(entry.blocks, [
    { kind: 'text', text: '看这张' },
    { kind: 'image', path: 'C:/shot/a.png' },
  ])
})

test('工具结果里的图片也保留成图片块', () => {
  const page: AgentHistoryPageView = {
    next_cursor: null,
    entries: [
      {
        type: 'message',
        seq: 1,
        message: message('assistant', [
          { type: 'tool_use', id: 'toolu_2', name: 'screenshot', input: {} },
        ]),
      },
      {
        type: 'message',
        seq: 2,
        message: message('user', [
          {
            type: 'tool_result',
            tool_use_id: 'toolu_2',
            content: [
              { type: 'text', text: '已截图' },
              { type: 'image', path: 'C:/shot/b.png' },
            ],
            is_error: false,
            artifact: { path: 'C:/spill/b.png', original_bytes: 2048 },
            task_id: null,
          },
        ]),
      },
    ],
  }
  const tool = entriesOf(page)[0]
  assert.ok(tool?.kind === 'tool')
  assert.deepEqual(tool.result, [
    { kind: 'text', text: '已截图' },
    { kind: 'image', path: 'C:/shot/b.png' },
  ])
  assert.deepEqual(tool.artifact, { path: 'C:/spill/b.png', original_bytes: 2048 })
})

test('历史回填与实时流走同一套归约：结果逐字相同', () => {
  // 用户那一行由 store 在发送时插入，两条路径都不经过它：比的是助手与工具
  const history = readFileHistory()
  assert.deepEqual(
    comparable(entriesOf({ next_cursor: null, entries: history.entries.slice(1) })),
    comparable(liveEntries(READ_FILE_EVENTS)),
  )
})

test('实时流把 is_error 当判决，不从文案前缀猜', () => {
  const entries = liveEntries([
    { type: 'tool_call_begin', id: 'toolu_3', name: 'shell_exec', args: { cmd: 'false' } },
    { type: 'tool_call_end', id: 'toolu_3', result_summary: 'boom', summary: '', is_error: true },
  ])
  const tool = entries[0]
  assert.ok(tool?.kind === 'tool')
  assert.equal(tool.status, 'error')
})

test('key 取自协议身份：重建多少次，条目身份都一样', () => {
  const first = entriesOf(readFileHistory())
  const second = entriesOf(readFileHistory())
  assert.deepEqual(first, second)
  assert.deepEqual(
    first.map((entry) => entry.id),
    ['m1', 'm2', 'toolu_1'],
  )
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

test('工具失败默认展开；历史回填带上 task_id（协议 ToolResult.task_id）；渲染端不记时长', () => {
  const called = liveEntries([
    { type: 'tool_call_begin', id: 'toolu_1', name: 'read_file', args: { path: 'a.md' } },
    { type: 'tool_call_end', id: 'toolu_1', result_summary: 'boom', summary: '', is_error: true },
  ])
  const failed = called[0]
  assert.ok(failed?.kind === 'tool')
  assert.equal(failed.open, true)
  assert.equal(failed.argsJson, JSON.stringify({ path: 'a.md' }, null, 2))
  assert.equal('durationMs' in failed, false, '耗时不再在渲染端量')

  const history = entriesOf(readFileHistory()).find((entry) => entry.kind === 'tool')
  assert.ok(history?.kind === 'tool')
  assert.equal(history.taskId, null, '不是后台任务的工具结果：task_id 为 null')
  assert.equal(history.open, undefined)

  const backgrounded = entriesOf({
    next_cursor: null,
    entries: [
      {
        type: 'message',
        seq: 1,
        message: message('assistant', [{ type: 'tool_use', id: 'toolu_2', name: 'shell_exec', input: { command: 'sleep 99' } }]),
      },
      {
        type: 'message',
        seq: 2,
        message: message('user', [
          {
            type: 'tool_result',
            tool_use_id: 'toolu_2',
            content: [{ type: 'text', text: 'Background task task-7 started.' }],
            is_error: false,
            artifact: null,
            task_id: 'task-7',
          },
        ]),
      },
    ],
  }).find((entry) => entry.kind === 'tool')
  assert.ok(backgrounded?.kind === 'tool')
  assert.equal(backgrounded.taskId, 'task-7', '任务卡凭 task_id 锚定，不搜正文')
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

test('装配自检发现按档位带 [错误] / [警告] 前缀', () => {
  assert.equal(readinessLine({ level: 'error', message: '工作目录不存在' }), '[错误] 工作目录不存在')
  assert.equal(readinessLine({ level: 'warning', message: '缺少 GITHUB_TOKEN' }), '[警告] 缺少 GITHUB_TOKEN')
})
