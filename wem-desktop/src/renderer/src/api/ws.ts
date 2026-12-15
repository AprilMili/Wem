/**
 * WebSocket + JSON-RPC 2.0 client
 *
 * 连接 wem-daemon 的 /ws 端点，提供：
 * - `rpc(method, params)`：发 JSON-RPC 请求，按 id 匹配响应，返回 Promise
 * - `onAgentEvent(handler)`：订阅 server 推送的 agent 流式 notification（AgentEvent）
 * - 自动重连
 *
 * 这是前端从 HTTP/axios 迁移到 WebSocket+JSON-RPC 的基础设施。
 * 对应后端 `wem-daemon/src/ws.rs` + `jsonrpc.rs`。
 */

import { wemBridge } from './wemBridge'
import type { DaemonStatus } from '../../../shared/daemonStatus'

// ─── JSON-RPC 2.0 协议类型 ─────────────────────────────────────

type RpcId = number | string

interface RpcRequest {
  jsonrpc: '2.0'
  id: RpcId
  method: string
  params?: unknown
}

interface RpcNotification {
  jsonrpc: '2.0'
  method: string
  params?: unknown
}

interface RpcResponse {
  jsonrpc: '2.0'
  id: RpcId
  result?: unknown
  error?: { code: number; message: string; data?: unknown }
}

type IncomingMessage = RpcResponse | RpcNotification

// ─── 错误 ──────────────────────────────────────────────────────

export class RpcError extends Error {
  /** JSON-RPC 错误码（如 -32601 method_not_found / -32001 not_found） */
  public code: number
  constructor(code: number, message: string) {
    super(message)
    this.name = 'RpcError'
    this.code = code
  }
}

// ─── notification 处理器 ──────────────────────────────────────
//
// 后端通过 notification 推送业务事件（agent.event / document.* / block.* 等）。
// 具体事件结构由业务层（api/types.ts 的 AgentEvent 等）定义，这里只透传 unknown。
// 注意：AgentEvent 是内部标记序列化 `{"type":"..."}`，见 api/types.ts。

type NotificationHandler = (params: unknown, method: string) => void

// ─── WS client ─────────────────────────────────────────────────

interface Pending {
  resolve: (value: unknown) => void
  reject: (error: Error) => void
}

/** 断线期间攒着的请求最多等多久：盖过重连退避最坏的几轮，还等不到就报错 */
const QUEUE_WAIT_MS = 15_000
/** 攒的条数上限：断线太久时队列不能无限长 */
const QUEUE_MAX = 200

export class WsClient {
  private ws: WebSocket | null = null
  private nextId = 1
  private pending = new Map<RpcId, Pending>()
  /** 断线期间发出的请求，连上后按先后发出。只攒连上过之后又断掉的那一段 */
  private queue: { req: RpcRequest; entry: Pending; timer: ReturnType<typeof setTimeout> }[] = []
  private reconnectHandlers = new Set<() => void>()
  private openHandlers = new Set<() => void>()
  private everConnected = false
  private agentHandlers = new Set<NotificationHandler>()
  private readonly resolveUrl: () => Promise<string>
  private reconnectDelay = 1000
  private shouldReconnect = true
  private connectPromise: Promise<void> | null = null
  private retryTimer: ReturnType<typeof setTimeout> | null = null

  constructor(resolveUrl: () => Promise<string>) {
    this.resolveUrl = resolveUrl
  }

  /** 建立连接（幂等，并发调用复用同一 Promise；已建立则不再另开 socket）。 */
  connect(): Promise<void> {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) return Promise.resolve()
    if (this.connectPromise) return this.connectPromise
    this.connectPromise = this.doConnect()
    return this.connectPromise
  }

  private async doConnect(): Promise<void> {
    let url: string
    try {
      url = await this.resolveUrl()
    } catch (error) {
      // 地址还拿不到（daemon 没就绪）：排一次退避重连，等主进程推 ready
      this.connectPromise = null
      this.scheduleReconnect()
      throw error
    }
    // daemon 校验回环绑定与握手 Origin；主进程负责规范化生产页面的 Origin
    await this.openSocket(url)
  }

  /** 按退避排一次重连；已经排上就不再排（断线与地址未就绪两条路共用） */
  private scheduleReconnect(): void {
    if (!this.shouldReconnect || this.retryTimer !== null) return
    const delay = this.reconnectDelay
    this.reconnectDelay = Math.min(this.reconnectDelay * 2, 10_000)
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null
      void this.connect().catch(() => {})
    }, delay)
  }

  /** 建立实际连接并挂事件（resolve 在 onopen，reject 在 onerror） */
  private openSocket(url: string): Promise<void> {
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(url)
      this.ws = ws
      ws.onopen = () => {
        this.reconnectDelay = 1000
        this.connectPromise = null
        resolve()
        // 每次连上（含第一次）都通知：列表类请求在连上之前发出的会被「WS 未连接」拒掉，靠这里补拉
        this.openHandlers.forEach((h) => {
          try {
            h()
          } catch {
            /* 单个 handler 异常不影响其他 */
          }
        })
        // 第一次连上不算重连。之后每一次连上，旧连接上的订阅都已经销毁
        const reconnected = this.everConnected
        this.everConnected = true
        if (reconnected) {
          this.reconnectHandlers.forEach((h) => h())
        }
        this.flushQueue()
      }
      ws.onmessage = (e) => {
        if (typeof e.data === 'string') this.handleMessage(e.data)
      }
      ws.onclose = () => {
        this.ws = null
        this.connectPromise = null
        // 拒绝所有 pending（连接断了）
        for (const p of this.pending.values()) p.reject(new Error('连接已关闭'))
        this.pending.clear()
        this.scheduleReconnect()
      }
      ws.onerror = () => reject(new Error(`WS 连接失败: ${url}`))
    })
  }

  private handleMessage(data: string) {
    let msg: IncomingMessage
    try {
      msg = JSON.parse(data)
    } catch {
      return
    }
    if ('id' in msg && msg.id != null && !('method' in msg)) {
      // 响应：按 id 匹配 pending
      const p = this.pending.get(msg.id)
      if (p) {
        this.pending.delete(msg.id)
        if (msg.error) p.reject(new RpcError(msg.error.code, msg.error.message))
        else p.resolve(msg.result)
      }
    } else if ('method' in msg) {
      // 通知：分发到 agent 处理器
      this.agentHandlers.forEach((h) => {
        try {
          h(msg.params, msg.method)
        } catch {
          /* 单个 handler 异常不影响其他 */
        }
      })
    }
  }

  /** 发 JSON-RPC 请求，返回结果。 */
  rpc<T = unknown>(method: string, params?: unknown): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const id = this.nextId++
      const entry: Pending = {
        resolve: (v) => resolve(v as T),
        reject,
      }
      const req: RpcRequest = { jsonrpc: '2.0', id, method, params }
      if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
        // 从没连上过，或者攒得太多：不攒，直接报错
        if (!this.everConnected || this.queue.length >= QUEUE_MAX) {
          reject(new Error('WS 未连接'))
          return
        }
        // 连上过又断了：这一条是在重连途中发出的，攒到连上再发
        const timer = setTimeout(() => {
          this.queue = this.queue.filter((queued) => queued.req !== req)
          reject(new Error('等待重连超时'))
        }, QUEUE_WAIT_MS)
        this.queue.push({ req, entry, timer })
        return
      }
      this.pending.set(id, entry)
      this.ws.send(JSON.stringify(req))
    })
  }

  /** 把断线期间攒下的请求按先后发出去。连接打开时才调 */
  private flushQueue(): void {
    const ws = this.ws
    if (!ws || ws.readyState !== WebSocket.OPEN || this.queue.length === 0) return
    const queued = this.queue
    this.queue = []
    for (const { req, entry, timer } of queued) {
      clearTimeout(timer)
      this.pending.set(req.id, entry)
      ws.send(JSON.stringify(req))
    }
  }

  /**
   * 断线后重新连上时调用。连接层的重连只把连接接回来：订阅跟着旧连接一起销毁，
   * 上层要在这里重新订阅，否则重连之后再收不到事件
   */
  onReconnect(handler: () => void): () => void {
    this.reconnectHandlers.add(handler)
    return () => this.reconnectHandlers.delete(handler)
  }

  /** 每次连接打开（含第一次）时调用：连上之前发失败的列表请求在这里补拉 */
  onOpen(handler: () => void): () => void {
    this.openHandlers.add(handler)
    return () => this.openHandlers.delete(handler)
  }

  /**
   * 订阅所有 notification（底层，收所有 method：agent.event / document / block 等）。
   * 名字历史遗留（原 agent 专用），实际收全部。上层用 onNotification(method, handler) 过滤。
   */
  onAgentEvent(handler: NotificationHandler): () => void {
    this.agentHandlers.add(handler)
    return () => this.agentHandlers.delete(handler)
  }

  /** 订阅 notification（method 过滤）。返回取消订阅。用于 knowledge 变更广播。 */
  onNotification(method: string, handler: (params: unknown) => void): () => void {
    const h: NotificationHandler = (_params, m) => {
      if (m === method) handler(_params)
    }
    return this.onAgentEvent(h)
  }
}

// ─── 单例（连本地 daemon /ws）──────────────────────────────────
//
// 端口只有主进程知道（它决定跑哪个构建的 daemon、要不要拉起、端口是几），界面
// 经 preload 的 daemon.status 跟随它，构建期不再烘死第二份会分叉的事实。
// 纯浏览器调试（没有 preload，vite dev server 直开）退回页面同源 /ws，由开发
// 代理转到同一个端口。

/** 主进程报的 daemon 端口；没就绪或不在 Electron 里为 null */
let daemonPort: number | null = null

function adoptPort(status: DaemonStatus): void {
  if (status.kind === 'ready') daemonPort = status.port
}

async function resolveWsUrl(): Promise<string> {
  if (daemonPort !== null) return `ws://127.0.0.1:${daemonPort}/ws`
  if (wemBridge() === null) {
    return `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`
  }
  throw new Error('daemon 还没就绪')
}

/** daemon 的 HTTP 根（资源 URL 用）。内容只能经 WS 取到，WS 连上即端口已知，
 *  所以真正用到它时缓存里已经有值 */
export function daemonHttpBase(): string {
  if (daemonPort !== null) return `http://127.0.0.1:${daemonPort}`
  return `${location.protocol}//${location.host}`
}

export const wsClient = new WsClient(resolveWsUrl)

/** 跟住主进程的状态：就绪那一下直接把连接接起来，不等下一次退避重连 */
function followDaemon(): void {
  const bridge = wemBridge()
  if (bridge === null) return
  // 取一次当前状态：可能在我们订阅之前就已经 ready 了。取不到只说明还没就绪，
  // 由下面的订阅补上，不必单独报错
  void bridge.daemon
    .status()
    .then(adoptPort)
    .catch(() => {})
  bridge.daemon.onStatus((status) => {
    adoptPort(status)
    // 连不上由 WsClient 自己的退避重连兜着，这里不重复报错
    if (status.kind === 'ready') void wsClient.connect().catch(() => {})
  })
}

followDaemon()
