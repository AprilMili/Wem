/**
 * 找已经在跑的 daemon，并握手确认它能不能用
 *
 * 两条线索：数据根下的发现文件、以及没有发现文件时的协议默认端口。
 *
 * 发现文件（<data_root>/daemon.json）由 daemon 启动时写下、退出时删掉：
 *   { "pid": 12382, "host": "127.0.0.1", "port": 6810,
 *     "version": "1ca5543e", "started_at": "RFC3339" }
 * 它可能是上次崩溃留下的残留（pid 已经不在了），所以文件只回答「去哪找」，
 * 谁真的应答 health 谁才算数。两个版本号一律以 health 的应答为准：文件里的 version
 * 与 started_at 只是给人看的，daemon 重启之后那份副本就过期了。
 *
 * 握手拿到两个数：protocol_version 是协议语义版本，唯一的兼容判据；version 是构建哈希
 * （git 短哈希 + dirty），只回答「你跑的是哪一版」——桌面端每改一次代码重编它就变，拿它拦连接
 * 会让前端永远连不上新编译的 daemon。
 *
 * 访问控制不在本轮：daemon 只绑回环、校验 Origin，没有 token。
 */

import { readFile } from 'node:fs/promises'

/** 本机回环地址：没有发现文件时按它探活 */
export const LOOPBACK_HOST = '127.0.0.1'

/** health 的应答里我们认的两件事 */
export interface Handshake {
  /** 构建标识（git 短哈希 + dirty）：只用于显示与排障，不参与兼容判定 */
  version: string
  /**
   * 协议语义版本：唯一的兼容判据。null = 对方不报协议版本（比这个字段还老的 daemon），
   * 按不兼容处理——但别去另起一个，端口上坐着的就是它
   */
  protocolVersion: number | null
}

/** 握手拿到的事实：哪个地址端口上坐着哪个构建、说的哪一版协议 */
export interface RunningDaemon extends Handshake {
  host: string
  port: number
}

export interface DiscoveryOptions {
  /** 发现文件路径；null = 这一路不存在 */
  discoveryFile: string | null
  /** 没有发现文件时的探测端口（协议默认端口） */
  port: number
}

/**
 * 单次 health 请求的超时。health 是本机回环请求：连不上会立刻拒绝，这个上限
 * 只防「端口被一个不回话的进程占着」把探活挂住。
 */
const PROBE_TIMEOUT_MS = 1000

export async function findRunningDaemon(options: DiscoveryOptions): Promise<RunningDaemon | null> {
  const discovered = options.discoveryFile === null ? null : await readDiscovery(options.discoveryFile)
  if (discovered !== null) {
    const handshake = await probeDaemon(discovered.host, discovered.port)
    if (handshake !== null) return { ...discovered, ...handshake }
    // 文件陈旧（那个地址端口上没人应答）：继续按配置端口找
  }
  const handshake = await probeDaemon(LOOPBACK_HOST, options.port)
  return handshake === null ? null : { host: LOOPBACK_HOST, port: options.port, ...handshake }
}

/**
 * 握手：health 应答里的 version 与 protocol_version。连不上返回 null——没在跑是常态，不是错误。
 * 应答里没有构建标识同样返回 null：握不上手的 daemon 不能复用。没有 protocol_version 的
 * 老 daemon 握得上手但 protocolVersion 为 null，交给调用方按不兼容处理。
 */
export async function probeDaemon(host: string, port: number): Promise<Handshake | null> {
  try {
    const response = await fetch(`http://${host}:${port}/api/v1/health`, {
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    })
    if (!response.ok) return null
    const body: unknown = await response.json()
    if (typeof body !== 'object' || body === null) return null
    const { version, protocol_version } = body as { version?: unknown; protocol_version?: unknown }
    if (typeof version !== 'string') return null
    return { version, protocolVersion: typeof protocol_version === 'number' ? protocol_version : null }
  } catch {
    return null
  }
}

export interface WaitOptions {
  port: number
  timeoutMs: number
  intervalMs: number
  /** 调用方判定的中止条件（子进程已退、被 stop 取代），每轮问一次 */
  isCancelled: () => boolean
}

/** 拉起 sidecar 之后等它就绪：轮询 health 直到应答，返回握手结果；超时或中止返回 null */
export async function waitForReady(options: WaitOptions): Promise<Handshake | null> {
  const deadline = Date.now() + options.timeoutMs
  while (Date.now() < deadline) {
    if (options.isCancelled()) return null
    const handshake = await probeDaemon(LOOPBACK_HOST, options.port)
    if (handshake !== null) return handshake
    if (options.isCancelled()) return null
    await new Promise((resolve) => setTimeout(resolve, options.intervalMs))
  }
  return null
}

/** 发现文件里我们用得上的两件事（版本不进这里：两个版本号都以 health 为准） */
interface DiscoveredDaemon {
  host: string
  port: number
}

/**
 * 读发现文件。不存在、坏掉、端口不成形、pid 已不在，全部当「没有发现文件」：
 * 这些情况下唯一可靠的判断者是 health 探活。
 */
async function readDiscovery(file: string): Promise<DiscoveredDaemon | null> {
  let parsed: unknown
  try {
    parsed = JSON.parse(await readFile(file, 'utf8'))
  } catch {
    // 读不到是常态（daemon 没在跑，或跑的是还不写发现文件的版本）
    return null
  }
  if (typeof parsed !== 'object' || parsed === null) return null
  if (!('port' in parsed) || !isPort(parsed.port)) return null
  // 崩溃残留：文件说的那个进程已经不在了，别再照着它连
  if ('pid' in parsed && typeof parsed.pid === 'number' && !processAlive(parsed.pid)) return null
  return {
    host:
      'host' in parsed && typeof parsed.host === 'string' && parsed.host !== ''
        ? parsed.host
        : LOOPBACK_HOST,
    port: parsed.port,
  }
}

function isPort(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value > 0 && value < 65_536
}

/** pid 还活着吗。signal 0 只做存在性检查；EPERM 说明进程在、只是不归我们 */
function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return errorCode(error) === 'EPERM'
  }
}

function errorCode(error: unknown): string | undefined {
  return typeof error === 'object' && error !== null && 'code' in error && typeof error.code === 'string'
    ? error.code
    : undefined
}
