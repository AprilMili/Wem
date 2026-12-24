/**
 * 终端会话（node --test 跑，假 preload 桥）
 *
 * 钉住：事件按当前主进程 pty id 路由（别的终端的输出不串进来）、退订即停、没人订阅时
 * 攒缓冲并在下次订阅时回放、退出与重开（换主进程 id、清缓冲）、关闭时退订桥并关主进程。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import '../../test/storeHarness.ts'
import type { TerminalBridge } from './terminal.ts'
import type { TerminalCreateOptions, TerminalExitEvent, TerminalOutputEvent } from '../../../shared/ipcChannels.ts'

const { createTerminalApi } = await import('@/api/terminal.ts')

function fakeBridge(): {
  bridge: TerminalBridge
  created: TerminalCreateOptions[]
  writes: Array<{ id: string; data: string | Uint8Array }>
  resizes: Array<{ id: string; cols: number; rows: number }>
  closed: string[]
  outputListeners: Set<(event: TerminalOutputEvent) => void>
  exitListeners: Set<(event: TerminalExitEvent) => void>
  emitOutput(id: string, text: string): void
  emitExit(id: string, exitCode: number): void
} {
  const created: TerminalCreateOptions[] = []
  const writes: Array<{ id: string; data: string | Uint8Array }> = []
  const resizes: Array<{ id: string; cols: number; rows: number }> = []
  const closed: string[] = []
  const outputListeners = new Set<(event: TerminalOutputEvent) => void>()
  const exitListeners = new Set<(event: TerminalExitEvent) => void>()
  let next = 0
  const bridge: TerminalBridge = {
    create: async (options) => {
      created.push(options)
      return `pty-${++next}`
    },
    write: async (id, data) => {
      writes.push({ id, data })
    },
    resize: async (id, cols, rows) => {
      resizes.push({ id, cols, rows })
    },
    close: async (id) => {
      closed.push(id)
    },
    onOutput: (handler) => {
      outputListeners.add(handler)
      return () => {
        outputListeners.delete(handler)
      }
    },
    onExited: (handler) => {
      exitListeners.add(handler)
      return () => {
        exitListeners.delete(handler)
      }
    },
    debugCount: async () => 0,
  }
  return {
    bridge,
    created,
    writes,
    resizes,
    closed,
    outputListeners,
    exitListeners,
    emitOutput(id, text) {
      const data = new TextEncoder().encode(text)
      for (const handler of [...outputListeners]) handler({ id, data })
    },
    emitExit(id, exitCode) {
      for (const handler of [...exitListeners]) handler({ id, exitCode })
    },
  }
}

test('open 建会话并把主进程 pty id 收在会话里：输出只路由给自己那个终端', async () => {
  const fake = fakeBridge()
  const api = createTerminalApi(fake.bridge)
  const session = await api.open({ cwd: 'C:\\work', cols: 80, rows: 24 })
  assert.deepEqual(fake.created, [{ cwd: 'C:\\work', cols: 80, rows: 24 }])
  assert.equal(api.get(session.id), session)
  assert.equal(api.get('term-404'), null)

  const received: string[] = []
  const off = session.subscribe((data) => received.push(new TextDecoder().decode(data)))
  fake.emitOutput('pty-2', '别的终端')
  fake.emitOutput('pty-1', '自己的')
  fake.emitOutput('pty-1', '输出')
  assert.deepEqual(received, ['自己的', '输出'])

  off()
  fake.emitOutput('pty-1', '退订之后')
  assert.deepEqual(received, ['自己的', '输出'])
})

test('write / resize 打给当前主进程 pty；退出回调带退出码、exitCode 跟着变', async () => {
  const fake = fakeBridge()
  const api = createTerminalApi(fake.bridge)
  const session = await api.open({ cols: 80, rows: 24 })
  assert.deepEqual(fake.created, [{ cols: 80, rows: 24 }], '省略 cwd 就不传 cwd，落在主进程家目录')

  await session.write('echo hi\r')
  await session.resize(120, 30)
  assert.deepEqual(fake.writes, [{ id: 'pty-1', data: 'echo hi\r' }])
  assert.deepEqual(fake.resizes, [{ id: 'pty-1', cols: 120, rows: 30 }])
  assert.equal(session.exitCode, null)

  const exits: number[] = []
  const off = session.onExit((code) => exits.push(code))
  fake.emitExit('pty-2', 9)
  fake.emitExit('pty-1', 0)
  assert.deepEqual(exits, [0])
  assert.equal(session.exitCode, 0)

  // 已经退出：后挂的监听立刻拿到退出码；再写不报错也没有调用
  const late: number[] = []
  session.onExit((code) => late.push(code))
  assert.deepEqual(late, [0])
  await session.write('退出了')
  assert.equal(fake.writes.length, 1)
  off()
})

test('没人订阅时攒缓冲：回来先按顺序回放，再接实时；退订不再收但缓冲留着', async () => {
  const fake = fakeBridge()
  const api = createTerminalApi(fake.bridge)
  const session = await api.open({ cols: 80, rows: 24 })

  fake.emitOutput('pty-1', '切走')
  fake.emitOutput('pty-1', '时')
  const back: string[] = []
  const off = session.subscribe((data) => back.push(new TextDecoder().decode(data)))
  assert.deepEqual(back, ['切走', '时'])
  fake.emitOutput('pty-1', '回来')
  assert.deepEqual(back, ['切走', '时', '回来'])
  off()

  fake.emitOutput('pty-1', '又切走')
  const again: string[] = []
  session.subscribe((data) => again.push(new TextDecoder().decode(data)))
  assert.deepEqual(again, ['切走', '时', '回来', '又切走'])
})

test('restart 换新的主进程 pty：清掉旧缓冲与退出码，旧 id 的事件不再进来', async () => {
  const fake = fakeBridge()
  const api = createTerminalApi(fake.bridge)
  const session = await api.open({ cols: 80, rows: 24 })
  const exits: number[] = []
  session.onExit((code) => exits.push(code))
  fake.emitOutput('pty-1', '旧输出')
  fake.emitExit('pty-1', 1)
  assert.equal(session.exitCode, 1)

  await session.restart()
  assert.equal(session.exitCode, null)
  assert.equal(fake.closed.length, 0, '已经退出的进程不用再 close')
  assert.equal(fake.created.length, 2)
  const received: string[] = []
  const off = session.subscribe((data) => received.push(new TextDecoder().decode(data)))
  assert.deepEqual(received, [], '旧缓冲清掉')
  fake.emitOutput('pty-1', '旧 id')
  fake.emitOutput('pty-2', '新输出')
  assert.deepEqual(received, ['新输出'])
  off()

  fake.emitExit('pty-2', 0)
  assert.deepEqual(exits, [1, 0])
})

test('close 关主进程 pty、退订桥上事件、从 api 摘掉；重复 close 是 no-op', async () => {
  const fake = fakeBridge()
  const api = createTerminalApi(fake.bridge)
  const session = await api.open({ cols: 80, rows: 24 })
  assert.equal(fake.outputListeners.size, 1)
  assert.equal(fake.exitListeners.size, 1)

  const received: string[] = []
  session.subscribe((data) => received.push(new TextDecoder().decode(data)))
  await api.close(session.id)
  assert.deepEqual(fake.closed, ['pty-1'])
  assert.equal(fake.outputListeners.size, 0)
  assert.equal(fake.exitListeners.size, 0)
  assert.equal(api.get(session.id), null)

  fake.emitOutput('pty-1', '关了之后')
  assert.deepEqual(received, [])
  await api.close(session.id)
  await session.close()
  assert.deepEqual(fake.closed, ['pty-1'], '幂等的关闭不重复发')
})

test('没有 preload 桥：available 为 false，open 说清只在桌面端可用', async () => {
  const api = createTerminalApi(null)
  assert.equal(api.available, false)
  await assert.rejects(api.open({ cols: 80, rows: 24 }), /终端只在桌面端可用/)
})