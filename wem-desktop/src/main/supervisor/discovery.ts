/**
 * 找已经在跑的 daemon，并握手确认它能不能用
 *
 * 两条线索：数据根下的发现文件、以及没有发现文件时的协议默认端口。
 *
 * 发现文件（<data_root>/daemon.json）由 daemon 启动时写下、退出时删掉：
 *   { "pid": 12382, "host": "127.0.0.1", "port": 6810,
 *     "version": "1ca5543e", "started_at": "RFC3339" }
 * 它可能是上次崩溃留下的残留（pid 已经不在了），所以文件只回答「去哪找」，
 * 谁真的应答 health 谁才算数。版本一律以 health 的应答为准：文件里的 version
 * 与 started_at 只是给人看的，daemon 重启之后那份副本就过期了。
 *
 * 访问控制不在本轮：daemon 只绑回环、校验 Origin，没有 token。
 */

import { readFile } from 'node:fs/promises'

/** 本机回环地址：没有发现文件时按它探活 */
export const LOOPBACK_HOST = '127.0.0.1'

/** 握手拿到的事实：哪个地址端口上坐着哪个版本 */
export interface RunningDaemon {
  host: string
  port: number
  version: string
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
    const version = await probeDaemon(discovered.host, discovered.port)
    if (version !== null) return { ...discovered, version }
    // 文件陈旧（那个地址端口上没人应答）：继续按配置端口找
  }
  const version = await probeDaemon(LOOPBACK_HOST, options.port)
  return version === null ? null : { host: LOOPBACK_HOST, port: options.port, version }
}

/**
 * 握手：health 应答里的 version。连不上返回 null——没在跑是常态，不是错误。
 * 应答里没有版本号同样返回 null：握不上手的 daemon 不能复用。
 */
export async function probeDaemon(host: string, port: number): Promise<string | null> {
  try {
    const response = await fetch(`http://${host}:${port}/api/v1/health`, {
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    })
    if (!response.ok) return null
    const body: unknown = await response.json()
    if (typeof body !== 'object' || body === null || !('version' in body)) return null
    return typeof body.version === 'string' ? body.version : null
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

/** 拉起 sidecar 之后等它就绪：轮询 health 直到应答，返回版本；超时或中止返回 null */
export async function waitForReady(options: WaitOptions): Promise<string | null> {
  const deadline = Date.now() + options.timeoutMs
  while (Date.now() < deadline) {
    if (options.isCancelled()) return null
    const version = await probeDaemon(LOOPBACK_HOST, options.port)
    if (version !== null) return version
    if (options.isCancelled()) return null
    await new Promise((resolve) => setTimeout(resolve, options.intervalMs))
  }
  return null
}

/** 发现文件里我们用得上的两件事（版本不进这里：它以 health 为准） */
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
