/**
 * 别处改动同步的纯逻辑（node --test，假时钟）：能不能采纳的闸门、失败退避重试、通知合并与补跑。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import {
  canAdoptRemote,
  createSyncScheduler,
  runRemoteSync,
  type SyncOutcome,
  type SyncSchedulerOptions,
} from './notifySync.ts'

class FakeClock {
  time = 0
  private nextId = 0
  private timers = new Map<number, { at: number; callback: () => void }>()

  now = (): number => this.time

  setTimeout = (callback: () => void, ms: number): number => {
    const id = ++this.nextId
    this.timers.set(id, { at: this.time + ms, callback })
    return id
  }

  clearTimeout = (handle: unknown): void => {
    this.timers.delete(handle as number)
  }

  /** 推进时钟并把到点的定时器按时间、注册顺序触发 */
  advance(ms: number): void {
    const until = this.time + ms
    for (;;) {
      let dueId: number | null = null
      let dueAt = Infinity
      for (const [id, timer] of this.timers) {
        if (timer.at > until) continue
        if (timer.at < dueAt || (timer.at === dueAt && (dueId === null || id < dueId))) {
          dueId = id
          dueAt = timer.at
        }
      }
      if (dueId === null) break
      const timer = this.timers.get(dueId)!
      this.timers.delete(dueId)
      this.time = timer.at
      timer.callback()
    }
    this.time = until
  }

  pending(): number[] {
    return [...this.timers.values()].map((timer) => timer.at).sort((a, b) => a - b)
  }
}

async function settle(): Promise<void> {
  for (let i = 0; i < 12; i++) await Promise.resolve()
}

function snapshot(version: string): DocumentSnapshot {
  return { version } as unknown as DocumentSnapshot
}

function schedulerOptions(clock: FakeClock, run: () => Promise<SyncOutcome>): SyncSchedulerOptions {
  return {
    gapMs: 50,
    retryBackoff: { firstMs: 2_000, maxMs: 30_000 },
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    run,
  }
}

test('拼输入法时不采纳外部快照：同步挂起等上屏，干净后再跑', async () => {
  const clock = new FakeClock()
  const state = { unsent: 0, pendingSaves: 0, composing: true, titleDraft: '标题', title: '标题' }
  let opened = 0
  const adopted: string[] = []
  let needsSync = false
  const scheduler = createSyncScheduler(
    schedulerOptions(clock, () =>
      runRemoteSync({
        isClean: () => canAdoptRemote(state),
        version: () => 'v1',
        open: async () => {
          opened += 1
          return snapshot('v2')
        },
        isNotFound: () => false,
        adopt: (next) => adopted.push(next.version),
        setNeedsSync: (on) => {
          needsSync = on
        },
        onFailure: (message) => assert.fail(`不该失败：${message}`),
        onRecovered: () => {},
        onGone: () => assert.fail('不该走文档没了'),
      }),
    ),
  )
  scheduler.notify()
  clock.advance(0)
  await settle()
  assert.equal(canAdoptRemote(state), false)
  assert.equal(opened, 0, '组合中不打开文档')
  assert.equal(needsSync, true, '挂起等本地干净')
  assert.deepEqual(clock.pending(), [], '挂起不排重试')

  state.composing = false
  scheduler.wake()
  clock.advance(50)
  await settle()
  assert.equal(opened, 1)
  assert.deepEqual(adopted, ['v2'])
  assert.equal(needsSync, false)
  scheduler.dispose()
})

test('标题草稿没提交前不采纳外部快照：保住草稿，草稿复位后再换', async () => {
  const clock = new FakeClock()
  const state = { unsent: 0, pendingSaves: 0, composing: false, titleDraft: '新标题', title: '旧标题' }
  let opened = 0
  const adopted: string[] = []
  let needsSync = false
  const scheduler = createSyncScheduler(
    schedulerOptions(clock, () =>
      runRemoteSync({
        isClean: () => canAdoptRemote(state),
        version: () => 'v1',
        open: async () => {
          opened += 1
          return snapshot('v2')
        },
        isNotFound: () => false,
        adopt: (next) => adopted.push(next.version),
        setNeedsSync: (on) => {
          needsSync = on
        },
        onFailure: (message) => assert.fail(`不该失败：${message}`),
        onRecovered: () => {},
        onGone: () => assert.fail('不该走文档没了'),
      }),
    ),
  )
  assert.equal(canAdoptRemote(state), false)
  scheduler.notify()
  clock.advance(0)
  await settle()
  assert.equal(opened, 0, '标题草稿没提交不换树，setTitle 吃不掉草稿')
  assert.equal(needsSync, true)

  state.titleDraft = state.title
  scheduler.wake()
  clock.advance(50)
  await settle()
  assert.equal(opened, 1)
  assert.deepEqual(adopted, ['v2'])
  scheduler.dispose()
})

test('同步失败：置 needsSync 并提示，2 秒后重试，成功后清提示并采纳', async () => {
  const clock = new FakeClock()
  let openCalls = 0
  const adopted: string[] = []
  let needsSync = false
  let failure: string | null = null
  let recovered = 0
  const scheduler = createSyncScheduler(
    schedulerOptions(clock, () =>
      runRemoteSync({
        isClean: () => true,
        version: () => 'v1',
        open: async () => {
          openCalls += 1
          if (openCalls === 1) throw new Error('连接断了')
          return snapshot('v2')
        },
        isNotFound: () => false,
        adopt: (next) => adopted.push(next.version),
        setNeedsSync: (on) => {
          needsSync = on
        },
        onFailure: (message) => {
          failure = message
        },
        onRecovered: () => {
          recovered += 1
          failure = null
        },
        onGone: () => assert.fail('不该走文档没了'),
      }),
    ),
  )
  scheduler.notify()
  clock.advance(0)
  await settle()
  assert.equal(openCalls, 1)
  assert.equal(needsSync, true, '失败不永久停摆，等重试')
  assert.equal(failure, '同步失败：连接断了，稍后重试')
  assert.deepEqual(adopted, [])
  assert.deepEqual(clock.pending(), [2_000], '排上 2 秒退避重试')

  clock.advance(1_999)
  await settle()
  assert.equal(openCalls, 1)
  clock.advance(1)
  await settle()
  assert.equal(openCalls, 2)
  assert.deepEqual(adopted, ['v2'])
  assert.equal(needsSync, false)
  assert.equal(failure, null, '成功后撤掉失败提示')
  assert.equal(recovered, 1)
  assert.deepEqual(clock.pending(), [], '成功后清掉退避')
  clock.advance(60_000)
  await settle()
  assert.equal(openCalls, 2, '成功后不再重试')
  scheduler.dispose()
})

test('跑着时又来通知：不并发，这一趟回来补跑一次', async () => {
  const clock = new FakeClock()
  let runs = 0
  const finishes: Array<(outcome: SyncOutcome) => void> = []
  const scheduler = createSyncScheduler(
    schedulerOptions(clock, () => {
      runs += 1
      return new Promise<SyncOutcome>((resolve) => {
        finishes.push(resolve)
      })
    }),
  )
  scheduler.notify()
  scheduler.notify()
  clock.advance(0)
  assert.equal(runs, 1, '同一批通知只跑一趟')

  scheduler.notify()
  scheduler.notify()
  assert.equal(runs, 1, '跑着时不并发第二趟')
  finishes[0]!('done')
  await settle()
  assert.equal(runs, 1, '等这一趟结束才排下一趟')
  assert.deepEqual(clock.pending(), [50], '回来后隔 gap 补跑一趟')
  clock.advance(50)
  assert.equal(runs, 2, '补跑一次')
  finishes[1]!('done')
  await settle()
  assert.deepEqual(clock.pending(), [], '补完不再跑')
  scheduler.dispose()
})

test('连续失败按 2/4/8/16/30/30 秒退避，封顶 30 秒', async () => {
  const clock = new FakeClock()
  let runs = 0
  const scheduler = createSyncScheduler(
    schedulerOptions(clock, async () => {
      runs += 1
      return 'retry'
    }),
  )
  scheduler.notify()
  clock.advance(0)
  await settle()
  for (const expectedDelay of [2_000, 4_000, 8_000, 16_000, 30_000, 30_000]) {
    assert.deepEqual(clock.pending(), [clock.now() + expectedDelay], `下一次退避应等 ${expectedDelay} ms`)
    clock.advance(expectedDelay)
    await settle()
  }
  assert.equal(runs, 7)
  scheduler.dispose()
})