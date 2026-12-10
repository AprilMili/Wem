/**
 * daemon 的活动查询：退出前用它决定「还有没有活在跑」。
 *
 * 主进程没有渲染进程那套 RPC 客户端，也不值得为一次查询建一套：Node 自带
 * WebSocket，发一条 JSON-RPC 请求、等应答、关连接就够。
 *
 * 取不到（daemon 已经退出、端口没了、超时）返回 null——「判断不了」不等于
 * 「没有活」，由调用方按超时路径处理（warn 后收走），不许卡死在这里。
 */

/** 与协议里的 DaemonActivity 一一对应；只声明用得到的两个字段（生成产物在渲染进程目录下，主进程的 tsconfig 不含它） */
export interface DaemonActivity {
  running_sessions: number
  running_tasks: number
}

/** 一次查询的超时：回环请求，连不上会立刻失败，这个上限只防「连上了不回话」 */
const QUERY_TIMEOUT_MS = 2000
/** 轮询间隔：等落定是退出路径上的事，半秒一次的响应足够，也不至于让退出拖得没边 */
const IDLE_POLL_MS = 500

/**
 * 问一次 daemon：现在有几个会话、几个后台任务在跑。
 * 连不上、握手失败、应答不成形都返回 null（判断不了）。
 */
export function readDaemonActivity(port: number, timeoutMs = QUERY_TIMEOUT_MS): Promise<DaemonActivity | null> {
  return new Promise((resolve) => {
    let settled = false
    let socket: WebSocket
    const finish = (activity: DaemonActivity | null): void => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      socket?.close()
      resolve(activity)
    }
    const timer = setTimeout(() => finish(null), timeoutMs)

    try {
      socket = new WebSocket(`ws://127.0.0.1:${port}/ws`)
    } catch (error) {
      console.warn('[activity] 连不上 daemon：', error)
      finish(null)
      return
    }
    socket.addEventListener('open', () => {
      socket.send(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'daemon.activity' }))
    })
    socket.addEventListener('message', (event) => finish(readActivityResponse(String(event.data))))
    // error 之后 close 也会来，finish 只认第一次
    socket.addEventListener('error', () => finish(null))
    socket.addEventListener('close', () => finish(null))
  })
}

/** 从应答里取两个数；形状不对就是 null（不猜） */
function readActivityResponse(raw: string): DaemonActivity | null {
  try {
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed !== 'object' || parsed === null || !('result' in parsed)) return null
    const { result } = parsed
    if (typeof result !== 'object' || result === null) return null
    if (!('running_sessions' in result) || !('running_tasks' in result)) return null
    const sessions = result.running_sessions
    const tasks = result.running_tasks
    if (typeof sessions !== 'number' || typeof tasks !== 'number') return null
    return { running_sessions: sessions, running_tasks: tasks }
  } catch {
    return null
  }
}

/**
 * 等 daemon 闲下来：会话数与后台任务数都归零才算落定。
 *
 * 判断不了或到上限都不算落定（返回 false），由调用方留痕后强制收走——
 * 退出流程不能因为查不到状态就无限等下去。
 */
export async function waitForIdle(
  read: () => Promise<DaemonActivity | null>,
  timeoutMs: number,
  pollMs = IDLE_POLL_MS,
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  for (;;) {
    const activity = await read()
    if (activity === null) return false
    if (activity.running_sessions === 0 && activity.running_tasks === 0) return true
    if (Date.now() + pollMs >= deadline) return false
    await new Promise((resolve) => setTimeout(resolve, pollMs))
  }
}

/** 退出路径用这个：轮询 daemon 的活动直到落定或超时 */
export function waitForDaemonIdle(port: number, timeoutMs: number): Promise<boolean> {
  return waitForIdle(() => readDaemonActivity(port), timeoutMs)
}
