/**
 * 退出流程的两条路径（node --test 跑，依赖全用假的）
 *
 * 要守住的三件事：owned 才等落定、owned 才收 daemon、非 owned 一行都不碰它。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { SETTLE_TIMEOUT_MS, shutdownForExit } from './shutdown.ts'
import type { ShutdownOptions } from './shutdown.ts'

/** 记下每次调用；每条断言就是一条「谁先谁后、调没调」 */
function fakeFlow(log: string[], overrides: Partial<ShutdownOptions> = {}): ShutdownOptions {
  return {
    isDaemonOwned: () => true,
    waitForSessionsToSettle: async (timeoutMs) => {
      log.push(`settle:${timeoutMs}`)
      return true
    },
    stopDaemon: async () => {
      log.push('stop')
    },
    warn: (message) => log.push(`warn:${message}`),
    quit: () => log.push('quit'),
    ...overrides,
  }
}

test('owned：等落定 → 收 daemon → 退出', async () => {
  const log: string[] = []
  await shutdownForExit(fakeFlow(log))
  assert.deepEqual(log, [`settle:${SETTLE_TIMEOUT_MS}`, 'stop', 'quit'])
})

test('owned 且到上限没落定：先留一条 warn，再收 daemon 退出', async () => {
  const log: string[] = []
  await shutdownForExit(
    fakeFlow(log, {
      waitForSessionsToSettle: async (timeoutMs) => {
        log.push(`settle:${timeoutMs}`)
        return false
      },
    }),
  )
  assert.deepEqual(log.slice(0, 2), [`settle:${SETTLE_TIMEOUT_MS}`, `warn:后台任务 ${SETTLE_TIMEOUT_MS / 1000} 秒内没有落定：收走 daemon，进行中的任务会被中断`])
  assert.deepEqual(log.slice(2), ['stop', 'quit'])
})

test('等落定抛错：留痕后照常收走并退出', async () => {
  const log: string[] = []
  await shutdownForExit(
    fakeFlow(log, {
      waitForSessionsToSettle: async () => {
        throw new Error('查询挂了')
      },
    }),
  )
  assert.equal(log.length, 3)
  assert.match(log[0] ?? '', /^warn:等待后台任务落定时出错：查询挂了/)
  assert.deepEqual(log.slice(1), ['stop', 'quit'])
})

test('non-owned：不等落定、不收 daemon，只退出（那个 daemon 可能是 TUI 的）', async () => {
  const log: string[] = []
  await shutdownForExit(fakeFlow(log, { isDaemonOwned: () => false }))
  assert.deepEqual(log, ['quit'])
})