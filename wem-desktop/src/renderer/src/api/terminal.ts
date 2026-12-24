/**
 * 终端会话（渲染端）：把 preload 的单次调用与事件包成带生命周期的会话
 *
 * 主进程里跑 node-pty，这里只持有会话：同一个会话 id 从开标签活到关标签；进程退出后
 * 可以在同一会话上 restart（标签与 id 不变）。切标签会卸载 TerminalView，所以会话在没
 * 人订阅时仍把输出攒进缓冲（最近 MAX_BACKLOG_BYTES），下次挂上先回放再接实时。
 *
 * 会话 id（term-N）是渲染端给标签用的 id，主进程 pty 的 id 藏在会话里：重开进程会换
 * 主进程 id，会话与标签的 id 不动。
 */

import type {
  TerminalCreateOptions,
  TerminalExitEvent,
  TerminalOutputEvent,
  WemBridge,
} from '../../../shared/ipcChannels'
import { wemBridge } from './wemBridge'

export type TerminalBridge = WemBridge['terminal']

/** 建标签时先给一个普通尺寸；TerminalView 挂上后按容器量出真实尺寸再 resize */
export const INITIAL_TERMINAL_COLS = 80
export const INITIAL_TERMINAL_ROWS = 24

/**
 * 没人订阅时最多攒这么多输出。切走标签再回来要能接着看，但攒全部输出会让跑一小时的
 * 构建把渲染进程内存吃满；256KB 足够回放最近几屏，超出就丢最旧的整块。
 */
const MAX_BACKLOG_BYTES = 256 * 1024

export interface TerminalSessionOptions {
  /** 工作台文件夹的绝对路径；省略就落在用户家目录 */
  cwd?: string
  cols: number
  rows: number
}

export interface TerminalSession {
  /** 渲染端会话 id（标签上的 terminalId） */
  readonly id: string
  /** 当前进程已退出时的退出码；还活着或还没退出过是 null */
  readonly exitCode: number | null
  write(data: string | Uint8Array): Promise<void>
  resize(cols: number, rows: number): Promise<void>
  /** 进程退出后重新起一个：会话 id 不变，清掉旧缓冲。还活着就先关掉旧的 */
  restart(): Promise<void>
  /** 订阅输出：先把缓冲回放一遍，再接实时；返回取消函数 */
  subscribe(handler: (data: Uint8Array) => void): () => void
  /** 订阅退出；已经退出就立刻回调一次。重开后再退出还会回调，返回取消函数 */
  onExit(handler: (exitCode: number) => void): () => void
  /** 关掉会话：退订桥、通知主进程 kill 并等退出。幂等 */
  close(): Promise<void>
}

export interface TerminalApi {
  /** 有没有 preload 终端桥（纯浏览器调试没有） */
  readonly available: boolean
  open(options: TerminalSessionOptions): Promise<TerminalSession>
  get(id: string): TerminalSession | null
  /** 关掉某个会话（关标签时调）；不存在是 no-op */
  close(id: string): Promise<void>
}

function createOptions(options: TerminalSessionOptions): TerminalCreateOptions {
  const cols = Math.max(1, Math.floor(options.cols))
  const rows = Math.max(1, Math.floor(options.rows))
  return options.cwd === undefined ? { cols, rows } : { cwd: options.cwd, cols, rows }
}

class TerminalSessionImpl implements TerminalSession {
  readonly id: string
  private readonly bridge: TerminalBridge
  private readonly options: TerminalSessionOptions
  private readonly forget: (id: string) => void
  private readonly offOutput: () => void
  private readonly offExit: () => void
  private readonly outputHandlers = new Set<(data: Uint8Array) => void>()
  private readonly exitHandlers = new Set<(exitCode: number) => void>()
  private readonly backlog: Uint8Array[] = []
  private backlogBytes = 0
  private mainId: string | null
  private exitCodeValue: number | null = null
  private isClosed = false

  constructor(
    bridge: TerminalBridge,
    id: string,
    options: TerminalSessionOptions,
    forget: (id: string) => void,
    mainId: string,
  ) {
    this.bridge = bridge
    this.id = id
    this.options = options
    this.forget = forget
    this.mainId = mainId
    this.offOutput = bridge.onOutput((event) => this.handleOutput(event))
    this.offExit = bridge.onExited((event) => this.handleExit(event))
  }

  get exitCode(): number | null {
    return this.exitCodeValue
  }

  write(data: string | Uint8Array): Promise<void> {
    const id = this.mainId
    if (id === null) return Promise.resolve()
    return this.bridge.write(id, data)
  }

  resize(cols: number, rows: number): Promise<void> {
    const id = this.mainId
    if (id === null) return Promise.resolve()
    return this.bridge.resize(id, Math.max(1, Math.floor(cols)), Math.max(1, Math.floor(rows)))
  }

  async restart(): Promise<void> {
    if (this.isClosed) throw new Error('终端会话已经关闭')
    const previous = this.mainId
    this.mainId = null
    if (previous !== null) {
      // 旧进程可能刚好退出（主进程表里已经没有它），关不掉不该挡住重开
      await this.bridge.close(previous).catch(() => {})
    }
    this.backlog.length = 0
    this.backlogBytes = 0
    this.exitCodeValue = null
    const next = await this.bridge.create(createOptions(this.options))
    if (this.isClosed) {
      // 等 create 的这段时间里标签被关了：别把新进程丢成没人管的终端
      await this.bridge.close(next).catch(() => {})
      throw new Error('终端会话已经关闭')
    }
    this.mainId = next
  }

  subscribe(handler: (data: Uint8Array) => void): () => void {
    for (const chunk of this.backlog) handler(chunk)
    this.outputHandlers.add(handler)
    return () => {
      this.outputHandlers.delete(handler)
    }
  }

  onExit(handler: (exitCode: number) => void): () => void {
    this.exitHandlers.add(handler)
    if (this.exitCodeValue !== null) handler(this.exitCodeValue)
    return () => {
      this.exitHandlers.delete(handler)
    }
  }

  async close(): Promise<void> {
    if (this.isClosed) return
    this.isClosed = true
    this.offOutput()
    this.offExit()
    this.outputHandlers.clear()
    this.exitHandlers.clear()
    this.forget(this.id)
    const id = this.mainId
    this.mainId = null
    if (id !== null) await this.bridge.close(id)
  }

  private handleOutput(event: TerminalOutputEvent): void {
    if (event.id !== this.mainId) return
    this.remember(event.data)
    for (const handler of [...this.outputHandlers]) handler(event.data)
  }

  private remember(data: Uint8Array): void {
    if (data.byteLength === 0) return
    while (this.backlog.length > 0 && this.backlogBytes + data.byteLength > MAX_BACKLOG_BYTES) {
      const dropped = this.backlog.shift()
      if (dropped !== undefined) this.backlogBytes -= dropped.byteLength
    }
    // 单块本身就超过上限也留这一块：切成两半可能截在转义序列中间
    this.backlog.push(data)
    this.backlogBytes += data.byteLength
  }

  private handleExit(event: TerminalExitEvent): void {
    if (event.id !== this.mainId) return
    this.mainId = null
    this.exitCodeValue = event.exitCode
    for (const handler of [...this.exitHandlers]) handler(event.exitCode)
  }
}

class TerminalApiImpl implements TerminalApi {
  readonly available: boolean
  private readonly bridge: TerminalBridge | null
  private readonly sessions = new Map<string, TerminalSession>()
  private nextSessionId = 0

  constructor(bridge: TerminalBridge | null) {
    this.bridge = bridge
    this.available = bridge !== null
  }

  async open(options: TerminalSessionOptions): Promise<TerminalSession> {
    const bridge = this.bridge
    if (bridge === null) throw new Error('终端只在桌面端可用')
    const normalized: TerminalSessionOptions = { ...options }
    const id = `term-${++this.nextSessionId}`
    const mainId = await bridge.create(createOptions(normalized))
    const session = new TerminalSessionImpl(bridge, id, normalized, (closedId) => {
      this.sessions.delete(closedId)
    }, mainId)
    this.sessions.set(id, session)
    return session
  }

  get(id: string): TerminalSession | null {
    return this.sessions.get(id) ?? null
  }

  async close(id: string): Promise<void> {
    const session = this.sessions.get(id)
    if (session === undefined) return
    await session.close()
  }
}

export function createTerminalApi(bridge: TerminalBridge | null): TerminalApi {
  return new TerminalApiImpl(bridge)
}

let defaultApi: TerminalApi | null = null

/** 当前窗口的终端 API；第一次用到这里才摸 window.wem，模块加载阶段不碰 DOM */
export function terminalApi(): TerminalApi {
  if (defaultApi === null) defaultApi = createTerminalApi(wemBridge()?.terminal ?? null)
  return defaultApi
}