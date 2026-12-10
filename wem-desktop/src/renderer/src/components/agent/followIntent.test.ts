/**
 * 贴底跟随意图的判定（node --test 跑，不碰 DOM）
 *
 * 三条要守住的：离底时不跟随、回底恢复跟随、程序化滚动与布局变化不改意图。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  FOLLOW_THRESHOLD_PX,
  distanceFromBottom,
  isOwnWrite,
  nextFollowing,
  stickScrollTop,
} from './followIntent.ts'
import type { ScrollGeometry } from './followIntent.ts'

/** 视口 600 高、内容 2000 高；scrollTop 决定离底多远 */
function geometryAt(scrollTop: number): ScrollGeometry {
  return { scrollTop, scrollHeight: 2000, clientHeight: 600 }
}

/** 恰好贴底时的 scrollTop */
const BOTTOM = 1400

test('停在底部：保持跟随', () => {
  assert.equal(nextFollowing(false, { kind: 'user-scroll', geometry: geometryAt(BOTTOM) }), true)
})

test('上滚离开底部（超过阈值）：不再跟随', () => {
  const up = geometryAt(BOTTOM - FOLLOW_THRESHOLD_PX - 100)
  assert.equal(distanceFromBottom(up), FOLLOW_THRESHOLD_PX + 100)
  assert.equal(nextFollowing(true, { kind: 'user-scroll', geometry: up }), false)
})

test('阈值之内仍算在底部：跟随不放掉', () => {
  const nearBottom = geometryAt(BOTTOM - (FOLLOW_THRESHOLD_PX - 1))
  assert.equal(nextFollowing(true, { kind: 'user-scroll', geometry: nearBottom }), true)
})

test('从上方滚回底部：恢复跟随', () => {
  assert.equal(nextFollowing(false, { kind: 'user-scroll', geometry: geometryAt(BOTTOM) }), true)
})

test('程序化滚动不改意图', () => {
  assert.equal(nextFollowing(false, { kind: 'programmatic-scroll' }), false)
  assert.equal(nextFollowing(true, { kind: 'programmatic-scroll' }), true)
})

test('布局变化不改意图（哪怕此刻几何上确实贴底）', () => {
  assert.equal(nextFollowing(false, { kind: 'layout' }), false)
  assert.equal(nextFollowing(true, { kind: 'layout' }), true)
})

test('贴底只在跟随中发生，且写到内容末尾', () => {
  assert.equal(stickScrollTop(false, geometryAt(0)), null)
  assert.equal(stickScrollTop(true, geometryAt(0)), BOTTOM)
  // 内容比视口短：贴到 0 就够
  assert.equal(stickScrollTop(true, { scrollTop: 0, scrollHeight: 300, clientHeight: 600 }), 0)
})

test('认出自己写的那次 scroll（留 1px 取整容差）', () => {
  assert.equal(isOwnWrite(1400, 1400), true)
  assert.equal(isOwnWrite(1401, 1400), true)
  assert.equal(isOwnWrite(1300, 1400), false)
  assert.equal(isOwnWrite(1400, null), false)
})