/**
 * store 级测试的基础设施：让渲染进程源码能在 node --test 里加载，并把 WebSocket 层换成可记录的替身。
 *
 * 源码按打包器规矩写（相对导入不带扩展名，@/ 指到 src/renderer/src），Node 的 ESM 两样都不认：
 * 挂一对 resolve / load 钩子补上，唯一换掉的模块是 api/wsClient —— 替身把每个 rpc 记下来、
 * 交给测试安在 port.rpc 上的处理函数，并保留 open / notification 的回调表让测试手动触发。
 * 钩子在模块求值时挂上，只管之后发起的导入：测试文件静态导入它，再用 await import() 拿被测模块。
 * 另外补上 window（wemBridge 读它：没有 preload 桥就是 null）与 localStorage（zustand persist 用）。
 */
import { registerHooks } from 'node:module'
import { existsSync } from 'node:fs'
import { fileURLToPath, pathToFileURL } from 'node:url'

const RENDERER_SRC = fileURLToPath(new URL('../src/', import.meta.url))
const WS_CLIENT_STUB = 'wem-test://ws-client'

const WS_CLIENT_SOURCE = `
const port = () => globalThis.__wemStoreHarness
export class RpcError extends Error {
  constructor(code, message) {
    super(message)
    this.name = 'RpcError'
    this.code = code
  }
}
export function daemonHttpBase() {
  return 'http://127.0.0.1:0'
}
export const wsClient = {
  connect: () => {
    port().connectCalls += 1
    return Promise.resolve()
  },
  rpc: (method, params) => {
    port().calls.push({ method, params })
    return port().rpc(method, params)
  },
  onOpen: (handler) => {
    port().openHandlers.add(handler)
    return () => {
      port().openHandlers.delete(handler)
    }
  },
  onNotification: (method, handler) => {
    const wrapped = (params) => handler(params)
    let set = port().notifications.get(method)
    if (set === undefined) {
      set = new Set()
      port().notifications.set(method, set)
    }
    set.add(wrapped)
    return () => {
      set.delete(wrapped)
    }
  },
}
`

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.endsWith('/api/wsClient') || specifier.endsWith('/api/wsClient.ts') || specifier === './wsClient') {
      return { url: WS_CLIENT_STUB, shortCircuit: true }
    }
    if (!specifier.startsWith('@/') && !specifier.startsWith('.')) return nextResolve(specifier, context)
    const aliased = specifier.startsWith('@/') ? pathToFileURL(RENDERER_SRC + specifier.slice(2)).href : specifier
    if (/\.[a-z]+$/i.test(aliased)) return nextResolve(aliased, context)
    // 无扩展名的导入：先补 .ts，再认目录入口（如 @/stores/chat → stores/chat/index.ts）
    let located = `${aliased}.ts`
    if (aliased.startsWith('file:') && !existsSync(fileURLToPath(located))) {
      const index = `${aliased}/index.ts`
      if (existsSync(fileURLToPath(index))) located = index
    }
    return nextResolve(located, context)
  },
  load(url, context, nextLoad) {
    if (url === WS_CLIENT_STUB) return { format: 'module', source: WS_CLIENT_SOURCE, shortCircuit: true }
    return nextLoad(url, context)
  },
})

// ─── 浏览器全局的最小替身 ─────────────────────────────────────────

const storage = new Map<string, string>()
const g = globalThis as unknown as Record<string, unknown>
const localStorageMock = {
  getItem: (key: string) => storage.get(key) ?? null,
  setItem: (key: string, value: string) => storage.set(key, value),
  removeItem: (key: string) => storage.delete(key),
}
// zustand persist 取的是 window.localStorage；wemBridge 取的是 window.wem（没桥 = null）
g.window = { wem: undefined, localStorage: localStorageMock }
g.localStorage = localStorageMock

// ─── 假 wsClient 的端口 ───────────────────────────────────────────

export interface RpcCall {
  method: string
  params: unknown
}

export interface StoreHarnessPort {
  rpc(method: string, params: unknown): Promise<unknown>
  calls: RpcCall[]
  notifications: Map<string, Set<(params: unknown) => void>>
  openHandlers: Set<() => void>
  connectCalls: number
}

/** 测试没单独处理的 rpc 用这份默认回答：列表类给空名单，别的当错（漏配就红） */
export async function defaultRpc(method: string): Promise<unknown> {
  switch (method) {
    case 'agent.model.list':
      return { models: [], model: '' }
    case 'sessions.list':
      return { sessions: [] }
    case 'settings.get':
      return {}
    default:
      throw new Error(`测试没配的 rpc: ${method}`)
  }
}

export const port: StoreHarnessPort = {
  rpc: defaultRpc,
  calls: [],
  notifications: new Map(),
  openHandlers: new Set(),
  connectCalls: 0,
}

;(globalThis as unknown as Record<string, unknown>).__wemStoreHarness = port

/** 清掉上一段测试的调用记录与处理函数（模块单例状态还在：各测试用不同的会话/标签键） */
export function resetPort(): void {
  port.rpc = defaultRpc
  port.calls = []
  port.connectCalls = 0
}

export function callsOf(method: string): unknown[] {
  return port.calls.filter((call) => call.method === method).map((call) => call.params)
}

/** 模拟连接打开（含断线后的重连）：只触发 onOpen 表 */
export function fireOpen(): void {
  for (const handler of [...port.openHandlers]) handler()
}

export function emitNotification(method: string, params: unknown): void {
  for (const handler of [...(port.notifications.get(method) ?? [])]) handler(params)
}

/** 让已排上的 Promise 与 queueMicrotask 都跑完 */
export async function flush(turns = 6): Promise<void> {
  for (let i = 0; i < turns; i += 1) await Promise.resolve()
  await new Promise<void>((resolve) => setTimeout(resolve, 0))
}