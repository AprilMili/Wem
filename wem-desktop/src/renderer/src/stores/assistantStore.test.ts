/**
 * 助手 store 的订阅账（node --test 跑，假 wsClient 替身）
 *
 * 钉住：挂上时找回最近一条全局会话并订阅一次；StrictMode 挂—卸—挂不重订、计数不泄漏；
 * 每次连上（只 onOpen）只补订一条；连上之前列表被拒时挂起等待，连上后重找会话并订上。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { defaultRpc, flush, fireOpen, port, resetPort } from '../../test/storeHarness.ts'
import { sessionSnapshot } from '../../test/chatFixtures.ts'

const { useAssistantStore } = await import('@/stores/assistantStore.ts')
const { RpcError } = await import('@/api/wsClient')
await useAssistantStore.getState().init()

/** 每个用例从空 store 开始（助手 shard 在真实应用里跨卸下保留，测试之间要清掉） */
async function fresh(): Promise<void> {
  useAssistantStore.getState().detach('assistant')
  await flush()
  useAssistantStore.setState({ chats: {} })
}

interface Recorder {
  subscribes: string[]
  unsubscribes: string[]
  list: () => Promise<{ sessions: Array<{ id: string; title: string; folder: string | null }> }>
}

function installRpc(
  list: () => Promise<{ sessions: Array<{ id: string; title: string; folder: string | null }> }> = async () => ({
    sessions: [],
  }),
): Recorder {
  resetPort()
  const subscribes: string[] = []
  const unsubscribes: string[] = []
  port.rpc = async (method, params) => {
    switch (method) {
      case 'sessions.list':
        return list()
      case 'session.subscribe': {
        const id = (params as { session_id: string }).session_id
        subscribes.push(id)
        return sessionSnapshot(id)
      }
      case 'session.unsubscribe':
        unsubscribes.push((params as { session_id: string }).session_id)
        return null
      default:
        return defaultRpc(method)
    }
  }
  return { subscribes, unsubscribes, list }
}

const GLOBAL_LIST = async () => ({
  sessions: [{ id: 's-global', title: '最近一条', folder: null }],
})

test('attach 找回最近一条全局会话并订阅一次；detach 退订一次', async () => {
  await fresh()
  const { subscribes, unsubscribes } = installRpc(GLOBAL_LIST)
  const store = useAssistantStore.getState()
  await store.attach('assistant')
  await flush()
  assert.deepEqual(subscribes, ['s-global'])
  assert.equal(useAssistantStore.getState().chats.assistant?.ctx.sessionId, 's-global')

  store.detach('assistant')
  await flush()
  assert.deepEqual(unsubscribes, ['s-global'])
})

test('StrictMode 挂—卸—挂同一拍：只订一次、不退订，最终卸下只退一次', async () => {
  await fresh()
  const { subscribes, unsubscribes } = installRpc(async () => ({
    sessions: [{ id: 's-strict', title: '严格模式', folder: null }],
  }))
  const store = useAssistantStore.getState()
  const first = store.attach('assistant')
  store.detach('assistant')
  const second = store.attach('assistant')
  await Promise.all([first, second])
  await flush()

  assert.deepEqual(subscribes, ['s-strict'])
  assert.deepEqual(unsubscribes, [])
  assert.equal(useAssistantStore.getState().chats.assistant?.ctx.sessionId, 's-strict')

  store.detach('assistant')
  await flush()
  assert.deepEqual(unsubscribes, ['s-strict'])
})

test('每次连上（onOpen）只补订一条 subscribe，没有第二条重连订阅', async () => {
  await fresh()
  const { subscribes, unsubscribes } = installRpc(async () => ({
    sessions: [{ id: 's-open', title: '重连', folder: null }],
  }))
  const store = useAssistantStore.getState()
  await store.attach('assistant')
  await flush()
  assert.deepEqual(subscribes, ['s-open'])

  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-open'], '一次连上只发一条 session.subscribe')

  store.detach('assistant')
  await flush()
  assert.deepEqual(unsubscribes, ['s-open'])
})

test('连上之前列表被拒：先挂起，连上（onOpen）后重找会话并订阅', async () => {
  await fresh()
  let failing = true
  const { subscribes } = installRpc(async () => {
    if (failing) throw new Error('WS 未连接')
    return { sessions: [{ id: 's-late', title: '晚到的会话', folder: null }] }
  })
  const store = useAssistantStore.getState()
  await store.attach('assistant')
  await flush()
  assert.deepEqual(subscribes, [], '列表拿不到时不订')

  failing = false
  fireOpen()
  await flush(10)
  assert.deepEqual(subscribes, ['s-late'], '连上后重找最近一条全局会话并订上')
  assert.equal(useAssistantStore.getState().chats.assistant?.ctx.sessionId, 's-late')

  store.detach('assistant')
  await flush()
})

test('重连补订撞上会话已删（-32001）：忘掉订阅、分片记一句、流式发送锁解开', async () => {
  await fresh()
  let gone = false
  const subscribes: string[] = []
  resetPort()
  port.rpc = async (method, params) => {
    switch (method) {
      case 'sessions.list':
        return { sessions: [{ id: 's-agone', title: '已删', folder: null }] }
      case 'session.subscribe': {
        const id = (params as { session_id: string }).session_id
        subscribes.push(id)
        if (gone) throw new RpcError(-32001, '会话不存在')
        return sessionSnapshot(id, { runState: 'running' })
      }
      case 'session.unsubscribe':
        return null
      default:
        return defaultRpc(method)
    }
  }
  const store = useAssistantStore.getState()
  await store.attach('assistant')
  await flush()
  assert.equal(useAssistantStore.getState().chats.assistant?.ctx.streaming, true)

  gone = true
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-agone'])
  const shard = useAssistantStore.getState().chats.assistant!
  assert.equal(shard.ctx.streaming, false, '流式发送锁解开')
  assert.deepEqual(shard.ctx.entries.at(-1), {
    kind: 'notice',
    id: 'l0',
    text: '这条会话已经不在了',
  })

  fireOpen()
  await flush()
  assert.equal(subscribes.length, 1, '忘掉之后不再重订')
  await fresh()
})

test('重连补订遇到网络错：保留订阅簿条目，下次连上再试', async () => {
  await fresh()
  let offline = false
  const subscribes: string[] = []
  resetPort()
  port.rpc = async (method, params) => {
    switch (method) {
      case 'sessions.list':
        return { sessions: [{ id: 's-aoff', title: '重连', folder: null }] }
      case 'session.subscribe': {
        const id = (params as { session_id: string }).session_id
        subscribes.push(id)
        if (offline) throw new Error('offline')
        return sessionSnapshot(id)
      }
      case 'session.unsubscribe':
        return null
      default:
        return defaultRpc(method)
    }
  }
  const store = useAssistantStore.getState()
  await store.attach('assistant')
  await flush()
  assert.deepEqual(subscribes, ['s-aoff'])

  offline = true
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-aoff'])
  assert.deepEqual(useAssistantStore.getState().chats.assistant?.ctx.entries, [], '网络错不写「不存在」')

  offline = false
  subscribes.length = 0
  fireOpen()
  await flush()
  assert.deepEqual(subscribes, ['s-aoff'], '条目还在，下次连上再订')
  await fresh()
})