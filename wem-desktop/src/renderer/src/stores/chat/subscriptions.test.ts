/**
 * 标签订阅簿（node --test 跑，纯记账）
 *
 * 钉住：0→1 才订、1→0 才退；退订推迟到微任务，StrictMode 的挂—卸—挂同一拍不白退也不重订；
 * 标签按登记的那条会话退，不靠分片 ctx。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createTabSubscriptions } from './subscriptions.ts'

function recorder() {
  const calls: string[] = []
  const book = createTabSubscriptions({
    subscribe: (sessionId) => calls.push(`subscribe:${sessionId}`),
    unsubscribe: (sessionId) => calls.push(`unsubscribe:${sessionId}`),
  })
  return { calls, book }
}

test('同一条会话挂两个标签只订一次；卸下第一个不退，最后一个卸下才退', async () => {
  const { calls, book } = recorder()
  book.attach('tabA', 's1')
  book.attach('tabB', 's1')
  assert.deepEqual(calls, ['subscribe:s1'])
  assert.deepEqual(book.tabsOf('s1'), ['tabA', 'tabB'])

  book.detach('tabA')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1'], '还挂着一个标签，不退订')

  book.detach('tabB')
  assert.deepEqual(calls, ['subscribe:s1'], '退订推迟到微任务')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1', 'unsubscribe:s1'])
  assert.deepEqual(book.entries(), [])
})

test('同键同会话重复挂是空操作；换会话先退旧会话（1→0）再订新会话', async () => {
  const { calls, book } = recorder()
  book.attach('tabA', 's1')
  book.attach('tabA', 's1')
  assert.deepEqual(calls, ['subscribe:s1'])
  assert.equal(book.sessionOf('tabA'), 's1')

  book.attach('tabA', 's2')
  assert.deepEqual(calls, ['subscribe:s1', 'subscribe:s2'])
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1', 'subscribe:s2', 'unsubscribe:s1'])
  assert.deepEqual(book.tabsOf('s1'), [])
  assert.deepEqual(book.tabsOf('s2'), ['tabA'])
})

test('StrictMode 挂—卸—挂同一拍：不退订也不重订，计数仍是一份', async () => {
  const { calls, book } = recorder()
  book.attach('tabA', 's1')
  book.detach('tabA')
  book.attach('tabA', 's1')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1'], '退订被撤回，订阅没重发')
  assert.deepEqual(book.tabsOf('s1'), ['tabA'])

  book.detach('tabA')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1', 'unsubscribe:s1'], '最终卸下只退一次')
})

test('退订发出去之后再挂同一会话：按 0→1 重新订', async () => {
  const { calls, book } = recorder()
  book.attach('tabA', 's1')
  book.detach('tabA')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1', 'unsubscribe:s1'])
  book.attach('tabB', 's1')
  assert.deepEqual(calls, ['subscribe:s1', 'unsubscribe:s1', 'subscribe:s1'])
})

test('forgetSession（会话销毁）抹掉挂它的标签也不发 unsubscribe；别的会话不动', async () => {
  const { calls, book } = recorder()
  book.attach('tabA', 's1')
  book.attach('tabB', 's1')
  book.attach('tabC', 's2')
  book.forgetSession('s1')
  await Promise.resolve()
  assert.deepEqual(calls, ['subscribe:s1', 'subscribe:s2'])
  assert.deepEqual(book.entries(), [['tabC', 's2']])
})