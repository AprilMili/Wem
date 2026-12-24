/**
 * 退出时「等任务落定」的判定（node --test 跑，活动来源用假的）
 *
 * 三个必守的点：两个计数都归零才算落定；还有活就一直等到上限；查不到就立刻
 * 按「判断不了」走超时路径，不许空转卡死退出。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { waitForIdle } from './daemonActivity.ts'
import type { DaemonActivityView } from '../renderer/src/api/generated/DaemonActivityView.ts'

const IDLE: DaemonActivityView = { running_sessions: 0, running_tasks: 0 }
const BUSY: DaemonActivityView = { running_sessions: 1, running_tasks: 2 }
const ONLY_TASKS: DaemonActivityView = { running_sessions: 0, running_tasks: 1 }

test('两个计数都归零才算落定', async () => {
  let calls = 0
  const settled = await waitForIdle(async () => (++calls >= 3 ? IDLE : BUSY), 5000, 1)
  assert.equal(settled, true)
  assert.equal(calls, 3)
})

test('只剩后台任务也不算落定', async () => {
  let calls = 0
  const settled = await waitForIdle(async () => (++calls >= 2 ? IDLE : ONLY_TASKS), 5000, 1)
  assert.equal(settled, true)
  assert.equal(calls, 2)
})

test('一直有活：等满上限后返回 false（交给调用方留痕并强制收走）', async () => {
  let calls = 0
  const settled = await waitForIdle(
    async () => {
      calls += 1
      return BUSY
    },
    60,
    10,
  )
  assert.equal(settled, false)
  assert.ok(calls > 1, `应当轮询多次，实际 ${calls} 次`)
})

test('查不到（daemon 连不上）= 判断不了：立刻返回 false，不空转', async () => {
  let calls = 0
  const settled = await waitForIdle(
    async () => {
      calls += 1
      return null
    },
    5000,
    10,
  )
  assert.equal(settled, false)
  assert.equal(calls, 1)
})
