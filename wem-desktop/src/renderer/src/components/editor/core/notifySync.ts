/**
 * 别处改动 → 本编辑器同步：什么时候能采纳后端那一版、失败怎么退避重试、通知怎么合并调度。
 *
 * 纯逻辑，不碰 React 和全局定时器：调度器的时间与定时器由参数交进来，单测用假时钟。
 * - canAdoptRemote：本地没待发、没在拼输入法、标题草稿没改，才允许换整棵树。
 * - runRemoteSync：跑一趟打开文档；失败交回 retry 让调度器退避，脏了交回 wait 等本地干净。
 * - createSyncScheduler：同一批通知按 gap 合并；跑着时又来通知回来补跑一趟；失败按退避重试。
 */
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'

export type SyncOutcome = 'done' | 'retry' | 'wait'

// ─── 能不能采纳 ────────────────────────────────────────────────

export interface LocalSyncState {
  /** 提交队列里还没回来的步数 */
  unsent: number
  /** 打字防抖里还没发出去的正文块数 */
  pendingSaves: number
  /** 正在拼输入法：上屏前模型是旧的，换了快照会改 innerHTML 把拼的字冲掉 */
  composing: boolean
  /** 标题草稿与已保存的标题不一致：没失焦提交前不能被 setTitle 吃掉 */
  titleDraft: string
  title: string
}

/** 本地这一刻干净到能整篇换成后端那一版。 */
export function canAdoptRemote(state: LocalSyncState): boolean {
  return (
    state.unsent === 0 &&
    state.pendingSaves === 0 &&
    !state.composing &&
    state.titleDraft === state.title
  )
}

// ─── 跑一趟同步 ────────────────────────────────────────────────

export interface RemoteSyncOptions {
  isClean: () => boolean
  version: () => string | null
  open: () => Promise<DocumentSnapshot>
  isNotFound: (error: unknown) => boolean
  adopt: (snapshot: DocumentSnapshot) => void
  setNeedsSync: (on: boolean) => void
  /** 同步失败：把原因交给界面提示 */
  onFailure: (message: string) => void
  /** 某次打开成功了（拿到最新版或确认版本一样）：撤掉失败提示 */
  onRecovered: () => void
  onGone: () => void
}

export async function runRemoteSync(options: RemoteSyncOptions): Promise<SyncOutcome> {
  if (options.version() === null) return 'done'
  if (!options.isClean()) {
    options.setNeedsSync(true)
    return 'wait'
  }
  options.setNeedsSync(false)
  let snapshot: DocumentSnapshot
  try {
    snapshot = await options.open()
  } catch (error) {
    if (options.isNotFound(error)) {
      options.setNeedsSync(false)
      options.onRecovered()
      options.onGone()
      return 'done'
    }
    const reason = error instanceof Error ? error.message : String(error)
    options.setNeedsSync(true)
    options.onFailure(`同步失败：${reason}，稍后重试`)
    return 'retry'
  }
  options.onRecovered()
  // 等的这一会儿用户又动手了（或开始拼输入法 / 标题草稿还没提交），先不打扰，干净了再同步
  if (!options.isClean()) {
    options.setNeedsSync(true)
    return 'wait'
  }
  if (snapshot.version !== options.version()) options.adopt(snapshot)
  return 'done'
}

// ─── 调度：通知合并 + 失败退避 ──────────────────────────────────

export interface RetryBackoff {
  /** 第一次重试等多久 */
  firstMs: number
  /** 连续失败时重试间隔的上限 */
  maxMs: number
}

export interface SyncSchedulerOptions {
  /** 两次同步开始之间至少隔多久：把同一批通知合成一趟 */
  gapMs: number
  retryBackoff: RetryBackoff
  /** 时钟与定时器注入点；缺省用系统时钟 */
  now?: () => number
  setTimeout?: (callback: () => void, ms: number) => unknown
  clearTimeout?: (handle: unknown) => void
  run: () => Promise<SyncOutcome>
}

export interface SyncScheduler {
  /** 收到一条「别处改了」通知：按 gap 合并成一趟；跑着时记一笔，回来补跑一趟 */
  notify(): void
  /** 本地已经干净（发完了 / 组合上屏了 / 标题提交了）：被 wait 挂起的那一趟再跑 */
  wake(): void
  /** 编辑器卸载：清掉排着的定时器，之后不再跑 */
  dispose(): void
}

export function createSyncScheduler(options: SyncSchedulerOptions): SyncScheduler {
  const { gapMs, retryBackoff, run } = options
  const now = options.now ?? Date.now
  const setTimer = options.setTimeout ?? ((callback: () => void, ms: number) => setTimeout(callback, ms))
  const clearTimer =
    options.clearTimeout ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>))

  let notifyTimer: unknown = null
  let retryTimer: unknown = null
  let running = false
  /** 跑着时又来了通知：这一趟回来后补跑一次 */
  let again = false
  let disposed = false
  let lastStart = Number.NEGATIVE_INFINITY
  /** 下一次失败重试等多久；成功后回到 firstMs */
  let retryDelay = retryBackoff.firstMs

  function clearNotifyTimer(): void {
    if (notifyTimer === null) return
    clearTimer(notifyTimer)
    notifyTimer = null
  }

  function clearRetryTimer(): void {
    if (retryTimer === null) return
    clearTimer(retryTimer)
    retryTimer = null
  }

  function start(): void {
    clearNotifyTimer()
    if (disposed || running) return
    running = true
    lastStart = now()
    void run().then(
      (outcome) => {
        running = false
        if (disposed) return
        if (outcome === 'retry') {
          again = false
          armRetry()
          return
        }
        retryDelay = retryBackoff.firstMs
        clearRetryTimer()
        if (outcome === 'wait') {
          again = false
          return
        }
        if (again) {
          again = false
          scheduleNotify()
        }
      },
      (error: unknown) => {
        // run 本不该抛；抛了当失败排退避，别把调度器卡在 running
        console.error('[sync] 同步回调抛错', error)
        running = false
        if (disposed) return
        again = false
        armRetry()
      },
    )
  }

  function armRetry(): void {
    if (disposed || retryTimer !== null) return
    const delay = retryDelay
    retryDelay = Math.min(retryDelay * 2, retryBackoff.maxMs)
    retryTimer = setTimer(() => {
      retryTimer = null
      start()
    }, delay)
  }

  function scheduleNotify(): void {
    if (disposed || notifyTimer !== null || retryTimer !== null) return
    const wait = Math.max(0, gapMs - (now() - lastStart))
    notifyTimer = setTimer(() => {
      notifyTimer = null
      start()
    }, wait)
  }

  return {
    notify() {
      if (disposed) return
      if (running) {
        again = true
        return
      }
      scheduleNotify()
    },
    wake() {
      if (disposed) return
      if (running) {
        again = true
        return
      }
      scheduleNotify()
    },
    dispose() {
      disposed = true
      again = false
      clearNotifyTimer()
      clearRetryTimer()
    },
  }
}