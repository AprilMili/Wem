/**
 * DaemonSupervisor 的场景测试（node --test 跑）
 *
 * 三个假 sidecar 场景 + 两条与「已有 daemon」打交道的路径：立刻退出、常驻、
 * 中途崩溃重启、版本不符（绝不另起）、发现文件指向别的端口（复用别人的）。
 * 断言的是 status() 的变化序列，不是内部字段。
 */

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import type { Server } from 'node:http'
import { createServer as createTcpServer } from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { DaemonSupervisor } from './index.ts'
import type { DaemonStatus, SupervisorOptions } from './index.ts'
import { LOOPBACK_HOST, probeDaemon } from './discovery.ts'

const FAKE_DAEMON = fileURLToPath(new URL('./fake-daemon.ts', import.meta.url))
const EXPECTED_VERSION = 'test-version'

/** 每个用例一个独占目录：日志、标记文件都在里面，用例之间互不干扰，跑完随系统清理 */
function workDir(): string {
  return mkdtempSync(path.join(os.tmpdir(), 'wem-supervisor-'))
}

/** 借系统分一个空闲端口（先绑再放），免得用例之间撞端口 */
async function freePort(): Promise<number> {
  const server = createTcpServer()
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  assert.notEqual(typeof address, 'string')
  const port = (address as { port: number }).port
  await new Promise<void>((resolve) => server.close(() => resolve()))
  return port
}

function supervisorOptions(
  dir: string,
  port: number,
  sidecarArgs: string[],
  overrides: Partial<SupervisorOptions> = {},
): SupervisorOptions {
  return {
    expectedVersion: EXPECTED_VERSION,
    discoveryFile: null,
    port,
    sidecar: { command: process.execPath, args: sidecarArgs, cwd: dir },
    logFile: path.join(dir, 'logs', 'desktop-daemon.log'),
    readyTimeoutMs: 4000,
    restartDelayMs: 10,
    pollIntervalMs: 20,
    ...overrides,
  }
}

/** 假 sidecar 的参数：模式 + 端口 + 版本（+ 可选的崩溃标记文件） */
function fakeDaemonArgs(mode: string, port: number, marker?: string): string[] {
  return [FAKE_DAEMON, mode, String(port), EXPECTED_VERSION, ...(marker ? [marker] : [])]
}

function recordStatuses(supervisor: DaemonSupervisor): DaemonStatus[] {
  const seen: DaemonStatus[] = []
  supervisor.onStatus((status) => seen.push(status))
  return seen
}

function kinds(seen: DaemonStatus[]): string[] {
  return seen.map((status) => status.kind)
}

/** 等到条件成立（时序靠条件与上限等，不靠 sleep 排顺序） */
async function until(condition: () => boolean, timeoutMs = 5000): Promise<void> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (condition()) return
    await new Promise((resolve) => setTimeout(resolve, 20))
  }
  throw new Error('等待条件超时')
}

/** 一个只应答 health 的「别人的 daemon」 */
async function startHealthServer(port: number, version: string): Promise<Server> {
  const server = createServer((request, response) => {
    if (request.url === '/api/v1/health') {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end(JSON.stringify({ status: 'ok', version }))
      return
    }
    response.writeHead(404)
    response.end()
  })
  await new Promise<void>((resolve) => server.listen(port, '127.0.0.1', resolve))
  return server
}

/** 一个确定已经不在的进程 id：起一个立刻退出的 node，拿它的 pid */
async function deadPid(): Promise<number> {
  const child = spawn(process.execPath, ['-e', ''], { stdio: 'ignore' })
  await once(child, 'exit')
  const { pid } = child
  if (pid === undefined) throw new Error('子进程没有 pid，拿不到「已不在」的 id')
  return pid
}

async function closeServer(server: Server): Promise<void> {
  await new Promise<void>((resolve) => server.close(() => resolve()))
}

test('立刻退出的 sidecar：30 秒内拉起 4 次后判 failed，并给出日志路径', async () => {
  const dir = workDir()
  const port = await freePort()
  const options = supervisorOptions(dir, port, fakeDaemonArgs('exit-immediately', port))
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  // 状态只在变化时推：重试不产生新的状态值，次数体现在 reason 里
  assert.deepEqual(kinds(seen), ['connecting', 'starting', 'failed'])
  // 4 次拉起每次都把状态设为 starting，去重后只推了一次
  assert.equal(kinds(seen).filter((kind) => kind === 'starting').length, 1)
  assert.deepEqual(status, supervisor.status())
  assert.equal(status.kind, 'failed')
  if (status.kind !== 'failed') return
  assert.match(status.reason, /4 次/)
  assert.equal(status.logPath, options.logFile)
  // 日志文件被建出来（子进程一启动就把 stdout/stderr 接到它上面）
  assert.equal(existsSync(options.logFile), true)
})

test('可执行文件不存在：立刻判 failed 并给出查日志的去处，不走崩溃重启', async () => {
  const dir = workDir()
  const port = await freePort()
  const options = supervisorOptions(dir, port, [], {
    sidecar: {
      command: path.join(dir, 'wem-does-not-exist.exe'),
      args: [],
      cwd: dir,
      missingHint: 'daemon 未能启动，日志见数据根 logs/ 目录下的 desktop-daemon.log',
    },
  })
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.equal(status.kind, 'failed')
  if (status.kind !== 'failed') return
  // 配置问题而不是崩溃：原因是「找不到」+ 怎么编，而不是「反复退出」
  assert.match(status.reason, /找不到 daemon 可执行文件/)
  assert.match(status.reason, /日志见/)
  assert.doesNotMatch(status.reason, /反复退出/)
  assert.deepEqual(kinds(seen), ['connecting', 'starting', 'failed'])
})

test('常驻 sidecar：ready 报 owned，stop 之后进程真的没了', async () => {
  const dir = workDir()
  const port = await freePort()
  const options = supervisorOptions(dir, port, fakeDaemonArgs('resident', port))
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(kinds(seen), ['connecting', 'starting', 'ready'])
  assert.deepEqual(status, { kind: 'ready', version: EXPECTED_VERSION, owned: true, port })

  await supervisor.stop()
  assert.deepEqual(supervisor.status(), { kind: 'stopped' })
  // 端口不再应答：收走的是真进程，不是只改了状态
  assert.equal(await probeDaemon(LOOPBACK_HOST, port), null)
})

test('中途崩溃的 sidecar：回到 starting 后重新拉起并再次 ready', async () => {
  const dir = workDir()
  const port = await freePort()
  const marker = path.join(dir, 'crashed.once')
  const options = supervisorOptions(dir, port, fakeDaemonArgs('crash-once', port, marker))
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const first = await supervisor.ensureStarted()
  assert.equal(first.kind, 'ready')

  await until(() => seen.filter((status) => status.kind === 'ready').length === 2)
  assert.deepEqual(kinds(seen), ['connecting', 'starting', 'ready', 'starting', 'ready'])

  // 两次拉起都留在日志里（stdout 被重定向到 logs/ 下）
  const log = readFileSync(options.logFile, 'utf8')
  assert.equal(log.match(/listening \d+/g)?.length, 2)

  await supervisor.stop()
})

test('版本不符：返回 version_mismatch，绝不另起一个 sidecar', async () => {
  const dir = workDir()
  const port = await freePort()
  const stub = await startHealthServer(port, 'someone-elses-build')
  // sidecar 指向一个不存在的可执行文件：真的拉起过就只会得到 failed
  const options = supervisorOptions(dir, port, [], {
    sidecar: { command: path.join(dir, 'wem-does-not-exist.exe'), args: [], cwd: dir },
  })
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'version_mismatch',
    running: 'someone-elses-build',
    expected: EXPECTED_VERSION,
  })
  assert.deepEqual(kinds(seen), ['connecting', 'version_mismatch'])
  assert.equal(existsSync(options.logFile), false)

  await closeServer(stub)
})

test('发现文件决定去哪找：版本以 health 为准，owned 为 false 且 stop 不动它', async () => {
  const dir = workDir()
  const configuredPort = await freePort()
  const actualPort = await freePort()
  const stub = await startHealthServer(actualPort, EXPECTED_VERSION)
  const discoveryFile = path.join(dir, 'daemon.json')
  writeFileSync(
    discoveryFile,
    JSON.stringify({
      pid: process.pid,
      host: '127.0.0.1',
      port: actualPort,
      // 文件里的版本不作数（daemon 重启后就过期），握手只认 health
      version: 'stale-from-file',
      started_at: new Date().toISOString(),
    }),
  )
  const options = supervisorOptions(dir, configuredPort, [], {
    discoveryFile,
    sidecar: { command: path.join(dir, 'wem-does-not-exist.exe'), args: [], cwd: dir },
  })
  const supervisor = new DaemonSupervisor(options)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'ready',
    version: EXPECTED_VERSION,
    owned: false,
    port: actualPort,
  })

  await supervisor.stop()
  // 别人的 daemon 还在跑，状态不谎报 stopped
  assert.equal(supervisor.status().kind, 'ready')
  assert.notEqual(await probeDaemon(LOOPBACK_HOST, actualPort), null)

  await closeServer(stub)
})

test('发现文件的 pid 已不在（崩溃残留）：当没有文件，回退按默认端口探活', async () => {
  const dir = workDir()
  const configuredPort = await freePort()
  const stalePort = await freePort()
  const stalePid = await deadPid()
  // 残留文件指向的这个 daemon 会给出「文件里的版本」——真照它连，结论会是 version_mismatch
  const stale = await startHealthServer(stalePort, 'from-stale-file')
  const configured = await startHealthServer(configuredPort, EXPECTED_VERSION)
  const discoveryFile = path.join(dir, 'daemon.json')
  writeFileSync(
    discoveryFile,
    JSON.stringify({
      pid: stalePid,
      host: '127.0.0.1',
      port: stalePort,
      version: 'from-stale-file',
      started_at: new Date().toISOString(),
    }),
  )
  const options = supervisorOptions(dir, configuredPort, [], {
    discoveryFile,
    sidecar: { command: path.join(dir, 'wem-does-not-exist.exe'), args: [], cwd: dir },
  })
  const supervisor = new DaemonSupervisor(options)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'ready',
    version: EXPECTED_VERSION,
    owned: false,
    port: configuredPort,
  })

  await supervisor.stop()
  await closeServer(stale)
  await closeServer(configured)
})