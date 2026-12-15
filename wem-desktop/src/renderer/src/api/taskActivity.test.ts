/**
 * 任务状态的宽判（node --test 跑，纯函数）
 *
 * 状态字串来自 daemon 的登记状态列，协议没有固定取值，所以这几条用例守的是
 * 「宁可多轮询，也不提前停」这条规则：认识的在跑词算在跑、认识的终态词算结束，
 * 其余一律按在跑处理。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { taskActivity } from './taskActivity.ts'

test('认识的在跑字样算在跑', () => {
  for (const status of ['running', 'RUNNING', 'started', 'active', 'pending', 'in_progress']) {
    assert.equal(taskActivity(status), 'active', status)
  }
})

test('认识的终态字样算结束（带尾巴的写法也认）', () => {
  for (const status of ['done', 'finished', 'exited(0)', 'failed', 'failed: exit 1', 'error', 'cancelled', 'killed', 'timeout', 'interrupted']) {
    assert.equal(taskActivity(status), 'finished', status)
  }
})

test('不认识的状态按在跑处理：不能提前停掉还在跑的任务输出', () => {
  for (const status of ['', 'queued', 'weird-state', '…']) {
    assert.equal(taskActivity(status), 'active', status)
  }
})
