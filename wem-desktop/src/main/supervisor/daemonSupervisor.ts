/**
 * DaemonSupervisor — daemon 的探活、拉起、盯守、收走
 *
 * 界面只认四个方法（status / ensureStarted / restart / stop），状态只有一份，
 * 每次变化经 onStatus 推给界面。
 *
 * 两条铁律：
 * 1. 协议版本不符绝不另起一个——端口上已经坐着一个协议对不上的 daemon，再拉一个要么
 *    绑不上端口，要么两个 daemon 各写一份数据库。把结论交给界面，让用户自己重启它。
 * 2. owned 只属于自己拉起来的那个。TUI 起的 daemon 不是我们的，退出与重启都不动它。
 *
 * 兼容只看协议版本（health 的 protocol_version，期望值取生成物里的 PROTOCOL_VERSION，与 daemon
 * 同源）；构建哈希（health 的 version）只进 ready 状态给人看，两边不同不拒绝。
 *
 * 本目录的模块由 node --test 直接执行（src/main/supervisor/index.test.ts），
 * Node 的类型剥离要求 import 写全扩展名，所以这里的相对导入带 .ts——tsconfig
 * 已开 allowImportingTsExtensions，打包侧（vite）同样认。
 */

import { findRunningDaemon, waitForReady } from './discovery.ts'
import { startSidecar } from './process.ts'
import type { Sidecar, SidecarExit, SidecarSpec } from './process.ts'
import { PROTOCOL_VERSION } from '../../renderer/src/api/generated/protocolConstants.ts'
import type { DaemonStatus } from '../../shared/daemonStatus'

export type { DaemonStatus }

export interface SupervisorOptions {
  /** 发现文件路径；null = daemon 侧还没写它，这一路不存在 */
  discoveryFile: string | null
  /** 没有发现文件时的探测/拉起端口（协议默认端口） */
  port: number
  /** 拉起什么 */
  sidecar: SidecarSpec
  /** 子进程 stdout/stderr 的落盘文件，失败时原样交给界面 */
  logFile: string
  /** 拉起后等就绪的上限 */
  readyTimeoutMs?: number
  /** 崩溃后重拉前的冷却 */
  restartDelayMs?: number
  /** 等就绪时的探活间隔 */
  pollIntervalMs?: number
}

interface ResolvedOptions extends SupervisorOptions {
  readyTimeoutMs: number
  restartDelayMs: number
  pollIntervalMs: number
}

/**
 * 崩溃重启预算：窗口内最多 3 次（第 4 次判 failed）。上限的作用是别让一个
 * 起不来的 daemon 把 CPU、日志和重启风暴一起带走——用户看到的是明确失败和日志路径。
 */
const RESTART_WINDOW_MS = 30_000
const MAX_RESTARTS_IN_WINDOW = 3

/**
 * 等就绪的上限。安装版首次启动要初始化数据库与索引，实测冷启动 14 秒；
 * 窗口按慢的那一端定。
 */
const DEFAULT_READY_TIMEOUT_MS = 60_000

/** 崩溃后重拉前的冷却：端口还没释放就抢，新 daemon 会绑不上 */
const DEFAULT_RESTART_DELAY_MS = 300

const DEFAULT_POLL_INTERVAL_MS = 200

export class DaemonSupervisor {
  private readonly options: ResolvedOptions
  private current: DaemonStatus = { kind: 'stopped' }
  private child: Sidecar | null = null
  /**
   * 当前 daemon 的生命周期是否归我们。不能由 child 是否存在推出来：崩溃后重拉的
   * 那一段里 child 是 null，但所有权还在我们手上（重启预算、退出收走都还成立）。
   */
  private owned = false
  /** 每次启动/停止都 +1：让在途的探活与旧子进程的 exit 认领失效 */
  private generation = 0
  /** 窗口内崩溃的时刻 */
  private crashes: number[] = []
  /** 我们自己收掉的子进程：它们的 exit 不算崩溃 */
  private deliberate = new WeakSet<Sidecar>()
  private listeners = new Set<(status: DaemonStatus) => void>()
  private starting: Promise<DaemonStatus> | null = null
  /** 等一个确定结果（ready / failed / version_mismatch / stopped）的调用方 */
  private waiters: Array<(status: DaemonStatus) => void> = []

  constructor(options: SupervisorOptions) {
    // 期望值来自生成物：拿到不是数字说明 protocolConstants.ts 没带它（生成物过期或被打包成了空壳），
    // 这时候比出来的任何结论都是假的，宁可启动就报清楚
    if (typeof PROTOCOL_VERSION !== 'number') {
      throw new Error('PROTOCOL_VERSION 不是数字：重新跑 wem-rs/scripts/gen-ts.ps1 生成 protocolConstants.ts')
    }
    this.options = {
      ...options,
      readyTimeoutMs: options.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS,
      restartDelayMs: options.restartDelayMs ?? DEFAULT_RESTART_DELAY_MS,
      pollIntervalMs: options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS,
    }
  }

  status(): DaemonStatus {
    return this.current
  }

  /** daemon 的生命周期是否归我们：退出流程与托盘菜单据此决定要不要动它 */
  isOwned(): boolean {
    return this.owned
  }

  /** 状态订阅：返回取消订阅。界面靠它把手上的状态与主进程对齐 */
  onStatus(listener: (status: DaemonStatus) => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  async ensureStarted(): Promise<DaemonStatus> {
    if (this.current.kind === 'ready') return this.current
    // 重启在途：等它出结果，不再探活也不再另起一个（否则会拉起第二个 sidecar）
    if (this.current.kind === 'starting') return this.awaitSettled()
    if (this.starting) return this.starting
    // 旧尝试被 restart 作废后仍会收尾；它不能把新一轮的 starting 清掉（清掉后下一次 ensureStarted 会再起一个）
    const attempt = this.discoverOrStart()
    const clear = (): void => {
      if (this.starting === attempt) this.starting = null
    }
    void attempt.then(clear, clear)
    this.starting = attempt
    return attempt
  }

  async restart(): Promise<DaemonStatus> {
    // 用户主动重试：重置崩溃预算，否则一次崩溃循环之后再也起不来
    this.crashes = []
    this.generation++
    const wasOwned = this.owned
    // 在途的启动尝试已被 generation 作废：摘掉它，下面的 ensureStarted 才不会被旧 Promise 挡回去
    // （旧 Promise 只会回来 awaitSettled，结果是 stopped，没人再拉起新 sidecar）
    this.starting = null
    await this.stopOwned()
    // 别人的 daemon 重启不了，就直接重新握手（ensureStarted 会认出它还在）；
    // 自己不拥有但正处在 starting 时也是我们那条尝试，落回 stopped 让等它的人拿到确定结果
    if (wasOwned || this.current.kind === 'starting') this.setStatus({ kind: 'stopped' })
    return this.ensureStarted()
  }

  async stop(): Promise<void> {
    this.crashes = []
    this.generation++
    const wasOwned = this.owned
    await this.stopOwned()
    // 别人的 daemon 还在跑，不谎报 stopped
    if (wasOwned) this.setStatus({ kind: 'stopped' })
    else this.resolveWaiters(this.current)
  }

  // ─── 探活与启动 ─────────────────────────────────────────────

  private async discoverOrStart(): Promise<DaemonStatus> {
    const generation = this.generation
    this.setStatus({ kind: 'connecting' })
    const found = await findRunningDaemon({
      discoveryFile: this.options.discoveryFile,
      port: this.options.port,
    })
    // 探活期间被 restart 取代：不拿旧结论去改状态、也不再起 sidecar，等新一轮的结果
    if (generation !== this.generation) return this.awaitSettled()
    if (found !== null) {
      this.owned = false
      if (found.protocolVersion === PROTOCOL_VERSION) {
        return this.setStatus({
          kind: 'ready',
          version: found.version,
          owned: false,
          port: found.port,
        })
      }
      // 绝不另起一个：结论交给界面，用户去重启那个 daemon
      return this.protocolMismatch(found.protocolVersion)
    }
    return this.startAndWait()
  }

  private async startAndWait(): Promise<DaemonStatus> {
    const generation = ++this.generation
    this.setStatus({ kind: 'starting' })

    let sidecar: Sidecar
    try {
      sidecar = startSidecar(this.options.sidecar, this.options.logFile)
    } catch (error) {
      return this.fail(`拉起 daemon 失败：${describeError(error)}`)
    }
    this.child = sidecar
    this.owned = true
    void sidecar.exited.then((exit) => this.onExit(generation, sidecar, exit))

    const handshake = await waitForReady({
      port: this.options.port,
      timeoutMs: this.options.readyTimeoutMs,
      intervalMs: this.options.pollIntervalMs,
      isCancelled: () => generation !== this.generation || this.child !== sidecar,
    })
    // 这次尝试被 stop()/restart() 取代（或在途重启已经接管）：等新链路出结果，
    // 别把「还在 starting」当结论交回去
    if (generation !== this.generation) return this.awaitSettled()
    if (handshake === null) {
      // 子进程已经自己退了：崩溃路径正在接管（重启或判失败），这里等它的结论
      if (this.child !== sidecar) return this.awaitSettled()
      // 进程还在但不回话：收掉，判失败
      await this.reap(sidecar)
      return this.fail(
        `daemon 在 ${Math.round(this.options.readyTimeoutMs / 1000)} 秒内没有应答 health`,
      )
    }
    if (handshake.protocolVersion !== PROTOCOL_VERSION) {
      // 自己拉起的 exe 协议对不上 = 那不是这一版构建（或端口被别的 daemon 抢了先），重启解决不了
      await this.reap(sidecar)
      // 进程已经收走，所有权随之交回：退出流程不必再去找一个不存在的子进程
      this.owned = false
      return this.protocolMismatch(handshake.protocolVersion)
    }
    return this.setStatus({
      kind: 'ready',
      version: handshake.version,
      owned: true,
      port: this.options.port,
    })
  }

  private protocolMismatch(runningProtocol: number | null): DaemonStatus {
    return this.setStatus({ kind: 'version_mismatch', runningProtocol, expectedProtocol: PROTOCOL_VERSION })
  }

  /** 崩溃路径的唯一入口：计入预算，要么排下一次重启，要么判 failed */
  private onExit(generation: number, sidecar: Sidecar, exit: SidecarExit): void {
    if (this.deliberate.has(sidecar)) return
    if (generation !== this.generation) return
    this.child = null

    // spawn 本身失败（命令不存在、没有执行权限）：这是配置问题，重试几次也一样，
    // 直接判 failed 并把怎么查（日志）说清楚，不占用崩溃重启预算
    if (exit.error !== undefined) {
      this.fail(`${this.options.sidecar.missingHint ?? 'daemon 未能启动'}（${exit.error}）`)
      return
    }

    const now = Date.now()
    this.crashes = this.crashes.filter((at) => now - at < RESTART_WINDOW_MS)
    this.crashes.push(now)
    if (this.crashes.length > MAX_RESTARTS_IN_WINDOW) {
      const how = exit.error ?? `exit=${exit.code ?? exit.signal ?? '?'}`
      this.fail(
        `daemon 反复退出：${RESTART_WINDOW_MS / 1000} 秒内 ${this.crashes.length} 次（最后一次 ${how}）`,
      )
      return
    }
    // 预算还够：立刻离开 ready（界面不该以为它还活着），再排下一次尝试
    this.setStatus({ kind: 'starting' })
    setTimeout(() => {
      if (generation !== this.generation) return
      void this.startAndWait().catch((error: unknown) => {
        this.fail(`重启 daemon 失败：${describeError(error)}`)
      })
    }, this.options.restartDelayMs)
  }

  // ─── 收走 ───────────────────────────────────────────────────

  private async stopOwned(): Promise<void> {
    const sidecar = this.child
    this.child = null
    this.owned = false
    if (sidecar !== null) await this.reap(sidecar)
  }

  /** 收掉一个子进程，并且让它的 exit 不被当成崩溃 */
  private async reap(sidecar: Sidecar): Promise<void> {
    if (this.child === sidecar) this.child = null
    this.deliberate.add(sidecar)
    await sidecar.stop()
  }

  // ─── 状态 ───────────────────────────────────────────────────

  private setStatus(status: DaemonStatus): DaemonStatus {
    // 与当前相同就不推：每次推送都是一条跨进程消息，崩溃重启时不能白烧
    if (sameStatus(status, this.current)) {
      this.current = status
      return status
    }
    this.current = status
    for (const listener of this.listeners) {
      try {
        listener(status)
      } catch (error) {
        // 单个监听者抛错不影响其他监听者，也不改状态机；但要留痕
        console.warn('[supervisor] 状态监听者抛错：', error)
      }
    }
    if (isSettled(status)) this.resolveWaiters(status)
    return status
  }

  private fail(reason: string): DaemonStatus {
    return this.setStatus({ kind: 'failed', reason, logPath: this.options.logFile })
  }

  private resolveWaiters(status: DaemonStatus): void {
    const waiting = this.waiters
    this.waiters = []
    for (const resolve of waiting) resolve(status)
  }

  /** 等一个确定结果。重启在途时把 ensureStarted 挂在这里，不让它再走一遍探活 */
  private awaitSettled(): Promise<DaemonStatus> {
    if (isSettled(this.current)) return Promise.resolve(this.current)
    return new Promise((resolve) => {
      this.waiters.push(resolve)
    })
  }
}

function isSettled(status: DaemonStatus): boolean {
  return (
    status.kind === 'ready' ||
    status.kind === 'failed' ||
    status.kind === 'version_mismatch' ||
    status.kind === 'stopped'
  )
}

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** 两份状态是不是同一份事实：union 的每个变体逐字段比，字段少所以直接写明 */
function sameStatus(left: DaemonStatus, right: DaemonStatus): boolean {
  if (left.kind === 'ready') {
    return (
      right.kind === 'ready' &&
      left.version === right.version &&
      left.owned === right.owned &&
      left.port === right.port
    )
  }
  if (left.kind === 'version_mismatch') {
    return (
      right.kind === 'version_mismatch' &&
      left.runningProtocol === right.runningProtocol &&
      left.expectedProtocol === right.expectedProtocol
    )
  }
  if (left.kind === 'failed') {
    return (
      right.kind === 'failed' &&
      left.reason === right.reason &&
      left.logPath === right.logPath
    )
  }
  // connecting / starting / stopped 没有载荷，类型相同就是同一份事实
  return left.kind === right.kind
}
