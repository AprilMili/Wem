/**
 * DaemonSupervisor 的场景测试（node --test 跑）
 *
 * 三个假 sidecar 场景 + 几条与「已有 daemon」打交道的路径：立刻退出、常驻、
 * 中途崩溃重启、协议版本不符（绝不另起）、构建不同协议相同（照常 ready）、
 * 发现文件指向别的端口（复用别人的）。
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
import { PROTOCOL_VERSION } from '../../renderer/src/api/generated/protocolConstants.ts'

const FAKE_DAEMON = fileURLToPath(new URL('./fake-daemon.ts', import.meta.url))
/** 假 daemon 自报的构建哈希：与协议版本无关，随便一个串 */
const BUILD = 'test-build'
/** 关掉假 daemon 的 http 服务后最多等多久：连接已全部掐断，回调再不来也只是慢，不等它 */
const CLOSE_SERVER_GRACE_MS = 2000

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

/** 假 sidecar 的参数：模式 + 端口 + 构建哈希 + 协议版本（+ 可选的崩溃标记文件） */
function fakeDaemonArgs(mode: string, port: number, protocol = PROTOCOL_VERSION, marker?: string): string[] {
  return [FAKE_DAEMON, mode, String(port), BUILD, String(protocol), ...(marker ? [marker] : [])]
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

/** 一个只应答 health 的「别人的 daemon」；protocolVersion 传 null 时 health 里不带这个字段 */
async function startHealthServer(
  port: number,
  version: string,
  protocolVersion: number | null = PROTOCOL_VERSION,
): Promise<Server> {
  const server = createServer((request, response) => {
    if (request.url === '/api/v1/health') {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end(
        JSON.stringify({
          status: 'ok',
          version,
          ...(protocolVersion === null ? {} : { protocol_version: protocolVersion }),
        }),
      )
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
  // 先掐掉所有连接（含 fetch 留下的 keep-alive 空闲连接）：close() 的回调要等连接全断，
  // 机器一慢连接断得晚，整个进程就跟着不退出；掐完还等不到回调就不再等（连接已经没了）
  server.closeAllConnections()
  await new Promise<void>((resolve) => {
    server.close(() => resolve())
    setTimeout(resolve, CLOSE_SERVER_GRACE_MS).unref()
  })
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
  assert.deepEqual(status, { kind: 'ready', version: BUILD, owned: true, port })

  await supervisor.stop()
  assert.deepEqual(supervisor.status(), { kind: 'stopped' })
  // 端口不再应答：收走的是真进程，不是只改了状态
  assert.equal(await probeDaemon(LOOPBACK_HOST, port), null)
})

test('中途崩溃的 sidecar：回到 starting 后重新拉起并再次 ready', async () => {
  const dir = workDir()
  const port = await freePort()
  const marker = path.join(dir, 'crashed.once')
  const options = supervisorOptions(dir, port, fakeDaemonArgs('crash-once', port, PROTOCOL_VERSION, marker))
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

test('starting 时 restart：旧尝试作废，restart 自己拉起重启后的 daemon，不停在 stopped', async () => {
  const dir = workDir()
  const port = await freePort()
  const options = supervisorOptions(dir, port, fakeDaemonArgs('resident', port))
  const supervisor = new DaemonSupervisor(options)
  let restarting: Promise<DaemonStatus> | null = null
  supervisor.onStatus((status) => {
    if (status.kind === 'starting' && restarting === null) {
      // 走异步任务再调用（界面经 IPC 调 restart 也发生在另一条任务上，不在状态回调的同步栈里重入）
      restarting = new Promise((resolve) => {
        setTimeout(() => resolve(supervisor.restart()), 0)
      })
    }
  })

  const first = await supervisor.ensureStarted()
  assert.notEqual(restarting, null, '应当经历过 starting 状态')
  try {
    const restarted = await restarting

    assert.deepEqual(restarted, { kind: 'ready', version: BUILD, owned: true, port })
    // 被作废的那次 ensureStarted 也要收敛（stopped 或这一轮的结果），不能永远挂着
    assert.ok(first.kind === 'stopped' || first.kind === 'ready', `旧调用停在 ${first.kind}`)
    assert.deepEqual(supervisor.status(), restarted)
    // 端口上真的有一个应答的 daemon：收掉旧的、拉起新的这两步都完成了
    assert.notEqual(await probeDaemon(LOOPBACK_HOST, port), null)
  } finally {
    // 断言失败也要把 sidecar 收走，否则子进程让测试进程退不出去
    await supervisor.stop()
  }
})

test('协议版本不同：返回 version_mismatch 带两边的协议版本号，绝不另起一个 sidecar', async () => {
  const dir = workDir()
  const port = await freePort()
  const stub = await startHealthServer(port, 'someone-elses-build', PROTOCOL_VERSION + 1)
  // sidecar 指向一个不存在的可执行文件：真的拉起过就只会得到 failed
  const options = supervisorOptions(dir, port, [], {
    sidecar: { command: path.join(dir, 'wem-does-not-exist.exe'), args: [], cwd: dir },
  })
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'version_mismatch',
    runningProtocol: PROTOCOL_VERSION + 1,
    expectedProtocol: PROTOCOL_VERSION,
  })
  assert.deepEqual(kinds(seen), ['connecting', 'version_mismatch'])
  assert.equal(existsSync(options.logFile), false)

  await closeServer(stub)
})

test('构建哈希不同、协议版本相同：照常 ready，带着 daemon 自己的构建标识', async () => {
  const dir = workDir()
  const port = await freePort()
  const stub = await startHealthServer(port, 'another-build')
  const options = supervisorOptions(dir, port, [])
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, { kind: 'ready', version: 'another-build', owned: false, port })
  assert.deepEqual(kinds(seen), ['connecting', 'ready'])

  await supervisor.stop()
  await closeServer(stub)
})

test('对方的 health 不报协议版本：按不兼容处理，runningProtocol 为 null', async () => {
  const dir = workDir()
  const port = await freePort()
  const stub = await startHealthServer(port, 'ancient-build', null)
  const options = supervisorOptions(dir, port, [])
  const supervisor = new DaemonSupervisor(options)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'version_mismatch',
    runningProtocol: null,
    expectedProtocol: PROTOCOL_VERSION,
  })

  await closeServer(stub)
})

test('自己拉起的 daemon 协议版本不同：收走它并报 version_mismatch', async () => {
  const dir = workDir()
  const port = await freePort()
  const options = supervisorOptions(dir, port, fakeDaemonArgs('resident', port, PROTOCOL_VERSION + 1))
  const supervisor = new DaemonSupervisor(options)
  const seen = recordStatuses(supervisor)

  const status = await supervisor.ensureStarted()

  assert.deepEqual(status, {
    kind: 'version_mismatch',
    runningProtocol: PROTOCOL_VERSION + 1,
    expectedProtocol: PROTOCOL_VERSION,
  })
  assert.deepEqual(kinds(seen), ['connecting', 'starting', 'version_mismatch'])
  // 收走的是真进程：端口不再应答
  assert.equal(await probeDaemon(LOOPBACK_HOST, port), null)
  assert.equal(supervisor.isOwned(), false)
})

test('发现文件决定去哪找：版本以 health 为准，owned 为 false 且 stop 不动它', async () => {
  const dir = workDir()
  const configuredPort = await freePort()
  const actualPort = await freePort()
  const stub = await startHealthServer(actualPort, BUILD)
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
    version: BUILD,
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
  // 残留文件指向的这个 daemon 协议对不上——真照它连，结论会是 version_mismatch
  const stale = await startHealthServer(stalePort, 'from-stale-file', PROTOCOL_VERSION + 1)
  const configured = await startHealthServer(configuredPort, BUILD)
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
    version: BUILD,
    owned: false,
    port: configuredPort,
  })

  await supervisor.stop()
  await closeServer(stale)
  await closeServer(configured)
})
