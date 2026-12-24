/**
 * 文件夹对话 store 的订阅账（node --test 跑，假 wsClient 替身）
 *
 * 钉住：按标签记账（不从分片 ctx 反读）；StrictMode 挂—卸—挂只订一次、不白退；
 * 快照没回来就卸下会退订且快照不落盘；两个标签挂同一会话第二个不订阅而镜像现状；
 * 挂着的会话才有重连补订，且每次连上只订一条；建会话后 prop 变更再 attach 不重订。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { defaultRpc, flush, fireOpen, port, resetPort } from '../../test/storeHarness.ts'
import { sessionSnapshot } from '../../test/chatFixtures.ts'
import type { AgentRunStateView } from '@/api/generated/AgentRunStateView'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'

const { useAgentStore } = await import('@/stores/agentStore.ts')
const { RpcError } = await import('@/api/wsClient')
await useAgentStore.getState().init()

const snapshot = sessionSnapshot

interface Recorder {
  subscribes: string[]
  unsubscribes: string[]
  snapshotOf: (sessionId: string, options?: { runState?: AgentRunStateView | null }) => SessionSnapshot
}

function installRpc(extra?: (method: string, params: unknown) => Promise<unknown> | undefined): Recorder {
  resetPort()
  const subscribes: string[] = []
  const unsubscribes: string[] = []
  const recorder: Recorder = {
    subscribes,
    unsubscribes,
    snapshotOf: (id, options) => snapshot(id, options),
  }
  port.rpc = async (method, params) => {
    const custom = extra?.(method, params)
    if (custom !== undefined) return custom
    switch (method) {
      case 'session.subscribe':
        subscribes.push((params as { session_id: string }).session_id)
        return snapshot((params as { session_id: string }).session_id)
      case 'session.unsubscribe':
        unsubscribes.push((params as { session_id: string }).session_id)
        return null
      default:
        return defaultRpc(method)
    }
  }
  return recorder
}

test('StrictMode 挂—卸—挂同一拍：只订一次、不退订；最终卸下只退一次（计数不泄漏）', async () => {
  const { subscribes, unsubscribes } = installRpc()
  const store = useAgentStore.getState()
  const tab = 'chat:strict'
  const first = store.attach(tab, 's-strict')
  store.detach(tab)
  const second = store.attach(tab, 's-strict')
  await Promise.all([first, second])
  await flush()

  assert.deepEqual(subscribes, ['s-strict'], '同一拍撤回退订后不重订')
  assert.deepEqual(unsubscribes, [])
  assert.equal(useAgentStore.getState().chats[tab]?.ctx.sessionId, 's-strict', '快照落进了分片')

  store.detach(tab)
  await flush()
  assert.deepEqual(unsubscribes, ['s-strict'], '最终卸下只退一次')
  await flush()
  assert.deepEqual(unsubscribes, ['s-strict'], '没有多退')
})

test('快照还没回来就卸下：退订发出去、快照不落盘（不把已卸下的标签复活）', async () => {
  resetPort()
  const subscribes: string[] = []
  const unsubscribes: string[] = []
  let finish: (() => void) | null = null
  port.rpc = async (method, params) => {
    if (method === 'session.subscribe') {
      const id = (params as { session_id: string }).session_id
      subscribes.push(id)
      return new Promise((resolve) => {
        finish = () => resolve(snapshot(id))
      })
    }
    if (method === 'session.unsubscribe') {
      unsubscribes.push((params as { session_id: string }).session_id)
      return null
    }
    return defaultRpc(method)
  }
  const store = useAgentStore.getState()
  const tab = 'chat:early'
  const attached = store.attach(tab, 's-early')
  store.detach(tab)
  await flush()
  assert.deepEqual(unsubscribes, ['s-early'], '卸下后立即退订（不靠分片 ctx.sessionId）')

  finish!()
  await attached
  await flush()
  assert.deepEqual(subscribes, ['s-early'])
  const shard = useAgentStore.getState().chats[tab]
  assert.equal(shard?.ctx.sessionId, null, '作废的订阅快照没有回填')
})

test('两个标签挂同一会话：第二个不订阅、镜像现状不空白；退一个不退，全退才退一次', async () => {
  const { subscribes, unsubscribes } = installRpc((method, params) => {
    if (method === 'session.subscribe') {
      const id = (params as { session_id: string }).session_id
      subscribes.push(id)
      // 快照回来时这轮正在跑：streaming 由 run_state 推出来
      return Promise.resolve(snapshot(id, { runState: 'running' }))
    }
    return undefined
  })
  const store = useAgentStore.getState()
  await store.attach('chat:pair-a', 's-pair')
  await flush()
  assert.equal(useAgentStore.getState().chats['chat:pair-a']?.ctx.streaming, true, '快照 run_state=running 推出 streaming')

  await store.attach('chat:pair-b', 's-pair')
  await flush()
  assert.deepEqual(subscribes, ['s-pair'], '第二块不再发订阅')
  const second = useAgentStore.getState().chats['chat:pair-b']
  assert.equal(second?.ctx.sessionId, 's-pair', '第二块分片被镜像（不空白）')
  assert.equal(second?.ctx.streaming, true, '镜像带着运行态')

  store.detach('chat:pair-a')
  await flush()
  assert.deepEqual(unsubscribes, [], '还挂着一个标签不退订')
  store.detach('chat:pair-b')
  await flush()
  assert.deepEqual(unsubscribes, ['s-pair'])
})

test('每次连上（onOpen）只补订一条 subscribe；已经卸下的会话不再重订', async () => {
  const { subscribes, unsubscribes } = installRpc()
  const store = useAgentStore.getState()
  await store.attach('chat:reconn', 's-reconn')
  await flush()
  assert.deepEqual(subscribes, ['s-reconn'])

  subscribes.length = 0
  fireOpen() // 模拟连上 / 断线后重连：只剩 onOpen 这一个入口
  await flush()
  assert.deepEqual(subscribes, ['s-reconn'], '一次连上只订一条（没有 onReconnect 的第二条）')

  store.detach('chat:reconn')
  await flush()
  assert.deepEqual(unsubscribes, ['s-reconn'])

  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, [], '已卸下的会话不再占订阅')
})

test('send 建会话：先订阅回填再挂乐观条目；prop 变化后再 attach 不重订，卸下退一次', async () => {
  const { subscribes, unsubscribes } = installRpc((method) => {
    if (method === 'sessions.create') return Promise.resolve({ session_id: 's-new' })
    if (method === 'session.send') return Promise.resolve(null)
    return undefined
  })
  const store = useAgentStore.getState()
  const tab = 'chat:new:flag'
  store.newBlank(tab, 'L:\\w')
  await store.send(tab, '你好')
  await flush()

  assert.deepEqual(subscribes, ['s-new'], '建会话后订阅一次')
  const shard = useAgentStore.getState().chats[tab]
  assert.equal(shard?.ctx.sessionId, 's-new')
  assert.equal(shard?.ctx.streaming, true)
  assert.equal(shard?.blankRequested, false)
  assert.equal(shard?.pendingFolder, null)
  assert.deepEqual(shard?.ctx.entries, [{ kind: 'user', id: 'l0', blocks: [{ kind: 'text', text: '你好' }] }])

  // 标签的 sessionId prop 从 null 变成新会话后，面板 effect 若再调 attach 也不该重订阅
  await store.attach(tab, 's-new')
  await flush()
  assert.deepEqual(subscribes, ['s-new'], '已挂着同一会话的 attach 是空操作')
  assert.deepEqual(unsubscribes, [])

  store.detach(tab)
  await flush()
  assert.deepEqual(unsubscribes, ['s-new'], '计数没被重复 attach 抬高，卸下就退订')
})

test('重连补订撞上会话已删（-32001）：忘掉订阅、分片记一句、流式发送锁解开', async () => {
  let gone = false
  const subscribes: string[] = []
  const { unsubscribes } = installRpc((method, params) => {
    if (method === 'session.subscribe') {
      const id = (params as { session_id: string }).session_id
      subscribes.push(id)
      if (gone) return Promise.reject(new RpcError(-32001, '会话不存在'))
      return Promise.resolve(snapshot(id, { runState: 'running' }))
    }
    return undefined
  })
  const store = useAgentStore.getState()
  const tab = 'chat:gone'
  await store.attach(tab, 's-gone')
  await flush()
  assert.deepEqual(subscribes, ['s-gone'])
  assert.equal(useAgentStore.getState().chats[tab]?.ctx.streaming, true)

  gone = true
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-gone'], '重连试过一次')
  const shard = useAgentStore.getState().chats[tab]!
  assert.equal(shard.ctx.streaming, false, '不再卡在流式发送锁')
  assert.deepEqual(shard.ctx.entries.at(-1), {
    kind: 'notice',
    id: 'l0',
    text: '这条会话已经不在了',
  })

  fireOpen()
  await flush()
  assert.equal(subscribes.length, 1, '忘掉之后下次重连不再订它')
  assert.deepEqual(unsubscribes, [], '只忘订阅不发退订')
  store.detach(tab)
  await flush()
})

test('重连补订遇到网络错：保留订阅簿条目，下次连上再试（不标会话已删）', async () => {
  let offline = false
  const subscribes: string[] = []
  installRpc((method, params) => {
    if (method === 'session.subscribe') {
      const id = (params as { session_id: string }).session_id
      subscribes.push(id)
      if (offline) return Promise.reject(new Error('offline'))
      return Promise.resolve(snapshot(id))
    }
    return undefined
  })
  const store = useAgentStore.getState()
  const tab = 'chat:offline'
  await store.attach(tab, 's-offline')
  await flush()
  assert.deepEqual(subscribes, ['s-offline'])

  offline = true
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-offline'], '失败前照常试一次')
  assert.deepEqual(useAgentStore.getState().chats[tab]?.ctx.entries, [], '网络错不写「不存在」')
  assert.equal(useAgentStore.getState().chats[tab]?.ctx.sessionId, 's-offline', '分片留着')

  offline = false
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-offline'], '订阅簿里的条目保留，下次连上再订')
  store.detach(tab)
  await flush()
})