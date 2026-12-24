/**
 * 对话公共动作（node --test 跑，假 wsClient 替身）
 *
 * 钉住：审批 / 回答提问送到 daemon 失败时，待办放回原处（不丢，不卡死这一轮）。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { callsOf, port, resetPort } from '../../../test/storeHarness.ts'

const { chatControls } = await import('@/stores/chat/controls.ts')
const { emptyContext } = await import('@/stores/chat/entry.ts')
const { emptyShard, patchShard } = await import('@/stores/chat/shard.ts')

type Shard = ReturnType<typeof emptyShard>

function hostWith(shard: Shard) {
  let chats: Record<string, Shard> = { k: shard }
  return {
    host: {
      shard: (key: string) => chats[key],
      patch: (key: string, next: Partial<Shard>) => {
        chats = patchShard(chats, key, () => next)
      },
    },
    ctx: () => chats.k.ctx,
  }
}

test('审批送达失败：pendingApproval 放回原处，可以再点一次', async () => {
  resetPort()
  port.rpc = async (method) => {
    if (method === 'session.resolve_permission') throw new Error('连接已关闭')
    throw new Error(`没配的 rpc: ${method}`)
  }
  const pending = { approvalId: 'ap1', toolName: 'shell', message: '要跑命令' }
  const { host, ctx } = hostWith({
    ...emptyShard(null),
    ctx: { ...emptyContext(), sessionId: 's1', pendingApproval: pending },
  })
  const controls = chatControls(host)
  const logged: unknown[] = []
  const original = console.error
  console.error = (...args: unknown[]) => logged.push(args)
  try {
    await controls.approve('k', { action: 'deny' })
  } finally {
    console.error = original
  }

  assert.deepEqual(ctx().pendingApproval, pending, '失败后审批回到界面上')
  assert.deepEqual(callsOf('session.resolve_permission'), [
    { session_id: 's1', approval_id: 'ap1', decision: { action: 'deny' } },
  ])
  assert.equal(logged.length, 1, '失败仍要留一条日志')
})

test('审批送达成功：pendingApproval 清掉', async () => {
  resetPort()
  port.rpc = async (method) => {
    if (method === 'session.resolve_permission') return null
    throw new Error(`没配的 rpc: ${method}`)
  }
  const { host, ctx } = hostWith({
    ...emptyShard(null),
    ctx: {
      ...emptyContext(),
      sessionId: 's2',
      pendingApproval: { approvalId: 'ap2', toolName: 'shell', message: '要跑命令' },
    },
  })
  await chatControls(host).approve('k', { action: 'allow_once' })
  assert.equal(ctx().pendingApproval, null)
})

test('草稿存在分片里：换一块分片的草稿互不相干，别的分片原样不动', () => {
  resetPort()
  let chats: Record<string, Shard> = {
    a: { ...emptyShard('/w/a'), draft: '写给 A 的' },
    b: emptyShard('/w/b'),
  }
  const controls = chatControls({
    shard: (key) => chats[key],
    patch: (key, next) => {
      chats = patchShard(chats, key, () => next)
    },
  })
  controls.setDraft('b', '写给 B 的')
  assert.equal(chats.a?.draft, '写给 A 的', 'A 的草稿不动')
  assert.equal(chats.b?.draft, '写给 B 的')
  controls.setDraft('没有这块', '丢掉')
  assert.deepEqual(Object.keys(chats).sort(), ['a', 'b'])
})