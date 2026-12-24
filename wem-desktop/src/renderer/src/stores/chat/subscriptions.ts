/**
 * 标签订阅簿与会话订阅簿
 *
 * createTabSubscriptions 按标签 id 记账（attach 登记、detach 按它退），不从分片 ctx 反读：
 * 快照还没回填时 ctx.sessionId 是 null，按它退会漏账。同一条会话被几个标签挂着有计数，
 * 0→1 才订、1→0 才退；退订推迟到微任务——StrictMode 的挂—卸—挂在同一拍，退订还没真发出去
 * 就被重新挂上，不白发一轮 unsubscribe/subscribe。
 *
 * createSessionSubscriptions 管实际订阅：同一条会话同时只发一次 subscribe（在途 Map + token
 * 作废），快照回来按此刻挂着的标签交给 apply；重连补订按会话分组，会话已删（isGone）时忘掉
 * 登记并用 apply(null) 记一句。纯逻辑，请求与标签簿由调用方交进来。
 */
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'

export interface SubscriptionIO {
  /** 0→1：去订这条会话（回来的快照由调用方回填给此刻挂着的标签） */
  subscribe(sessionId: string): void
  /** 1→0：退订（在微任务里调用；此刻已没有挂着的标签） */
  unsubscribe(sessionId: string): void
}

export interface TabSubscriptions {
  /** 标签挂到一条会话；同键同会话重复调用无事发生 */
  attach(tabKey: string, sessionId: string): void
  detach(tabKey: string): void
  /** 会话销毁：抹掉挂它的所有标签，不发 unsubscribe（会话本身在销毁） */
  forgetSession(sessionId: string): void
  /** 此刻挂着这条会话的标签（按登记顺序） */
  tabsOf(sessionId: string): string[]
  /** 标签此刻挂着的会话；没挂返回 null */
  sessionOf(tabKey: string): string | null
  /** 全部挂着会话的标签（重连重订只订这些） */
  entries(): [string, string][]
}

export function createTabSubscriptions(io: SubscriptionIO): TabSubscriptions {
  const tabs = new Map<string, string>()
  const counts = new Map<string, number>()
  /** 已排进退订微任务的会话 */
  const releasing = new Set<string>()

  const add = (tabKey: string, sessionId: string): void => {
    tabs.set(tabKey, sessionId)
    const count = (counts.get(sessionId) ?? 0) + 1
    counts.set(sessionId, count)
    if (count > 1) return
    // 同一拍里刚卸下又挂上：退订还没发出去，上一轮订阅还在（失败的话重连会补订），不重订
    if (releasing.delete(sessionId)) return
    io.subscribe(sessionId)
  }

  const remove = (tabKey: string): void => {
    const sessionId = tabs.get(tabKey)
    if (sessionId === undefined) return
    tabs.delete(tabKey)
    const count = (counts.get(sessionId) ?? 1) - 1
    if (count > 0) {
      counts.set(sessionId, count)
      return
    }
    counts.delete(sessionId)
    if (releasing.has(sessionId)) return
    releasing.add(sessionId)
    queueMicrotask(() => {
      if (!releasing.delete(sessionId)) return
      if ((counts.get(sessionId) ?? 0) > 0) return
      io.unsubscribe(sessionId)
    })
  }

  return {
    attach(tabKey, sessionId) {
      const current = tabs.get(tabKey)
      if (current === sessionId) return
      if (current !== undefined) remove(tabKey)
      add(tabKey, sessionId)
    },
    detach(tabKey) {
      remove(tabKey)
    },
    forgetSession(sessionId) {
      for (const [tabKey, bound] of tabs) if (bound === sessionId) tabs.delete(tabKey)
      counts.delete(sessionId)
      releasing.delete(sessionId)
    },
    tabsOf(sessionId) {
      const keys: string[] = []
      for (const [tabKey, bound] of tabs) if (bound === sessionId) keys.push(tabKey)
      return keys
    },
    sessionOf(tabKey) {
      return tabs.get(tabKey) ?? null
    },
    entries() {
      return [...tabs.entries()]
    },
  }
}

/** 一条会话的订阅怎么取：subscribeInto 取全量（resume=false），重连补订走续传（缺省） */
export interface SessionSubscriptionIO {
  subscribe(sessionId: string, resume?: boolean): Promise<SessionSnapshot | null>
  /** 1→0 真去退 daemon 侧订阅（退订前 unsubscribe() 已作废在途 token） */
  unsubscribe(sessionId: string): void
  /** 这条错误是不是 -32001（会话已经不存在） */
  isGone(error: unknown): boolean
}

/** 会话订阅簿要用标签簿的两件事：此刻挂着谁、会话没了抹掉登记 */
export interface SessionSubscriptionBook {
  tabsOf(sessionId: string): string[]
  forgetSession(sessionId: string): void
}

/** 快照回填适配：tabs 是此刻挂着这条会话的标签（由调用方筛还活着的/主视图）；snapshot=null 表示会话已删 */
export type ApplySessionSnapshot = (
  tabs: string[],
  sessionId: string,
  snapshot: SessionSnapshot | null,
) => boolean

export interface SessionSubscriptions {
  /**
   * 订一条会话并把快照交给 apply；同一条会话在途时复用同一趟。
   * 返回是否真的回填了（失败、作废、没有可回填的标签都是 false）。
   */
  subscribeInto(sessionId: string, apply: ApplySessionSnapshot): Promise<boolean>
  /** 重连补订：按会话分组，同一会话只发一次；gone 则忘订阅并 apply(null) */
  resubscribe(attachedSessions: Iterable<readonly [string, string]>): Promise<void>
  /** 1→0：作废在途订阅并退 daemon 侧订阅 */
  unsubscribe(sessionId: string): void
  /** 会话已删：抹掉登记与在途订阅，并用 apply(null) 给分片记一句（不发送退订） */
  dropGone(sessionId: string): void
}

export function createSessionSubscriptions(
  io: SessionSubscriptionIO,
  book: SessionSubscriptionBook,
): SessionSubscriptions {
  /** 正在订的会话：同一会话同时只发一次 session.subscribe */
  const inFlight = new Map<string, { token: symbol; promise: Promise<boolean> }>()
  /** 每条会话的回填适配（subscribeInto 登记，resubscribe/dropGone 沿用） */
  const applies = new Map<string, ApplySessionSnapshot>()

  const dropGone = (sessionId: string): void => {
    const apply = applies.get(sessionId)
    inFlight.delete(sessionId)
    applies.delete(sessionId)
    book.forgetSession(sessionId)
    apply?.([], sessionId, null)
  }

  const subscribeInto = (sessionId: string, apply: ApplySessionSnapshot): Promise<boolean> => {
    applies.set(sessionId, apply)
    const pending = inFlight.get(sessionId)
    if (pending !== undefined) return pending.promise
    const token = Symbol(sessionId)
    const run = (async (): Promise<boolean> => {
      try {
        const snapshot = await io.subscribe(sessionId, false)
        if (snapshot === null) return false
        // 等快照的这段时间里已经退订或重订过：这一次作废，不落盘
        if (inFlight.get(sessionId)?.token !== token) return false
        const tabs = book.tabsOf(sessionId)
        if (tabs.length === 0) return false
        return apply(tabs, sessionId, snapshot)
      } catch (e) {
        console.error('[session] subscribe', e)
        return false
      } finally {
        if (inFlight.get(sessionId)?.token === token) inFlight.delete(sessionId)
      }
    })()
    inFlight.set(sessionId, { token, promise: run })
    return run
  }

  return {
    subscribeInto,

    async resubscribe(attachedSessions) {
      // 按会话分组：同一条会话的几块标签只发一次 subscribe
      const bySession = new Map<string, string[]>()
      for (const [tabKey, sessionId] of attachedSessions) {
        const keys = bySession.get(sessionId) ?? []
        keys.push(tabKey)
        bySession.set(sessionId, keys)
      }
      for (const sessionId of bySession.keys()) {
        const apply = applies.get(sessionId)
        if (apply === undefined) continue
        try {
          const snapshot = await io.subscribe(sessionId)
          if (snapshot === null) continue
          // 续传上了就等 daemon 补发，不拿全量快照重建
          if (snapshot.main_agent.resumed_from != null) continue
          const tabs = book.tabsOf(sessionId)
          if (tabs.length === 0) continue
          apply(tabs, sessionId, snapshot)
        } catch (e) {
          if (io.isGone(e)) {
            dropGone(sessionId)
            continue
          }
          console.error('[session] resubscribe', e)
        }
      }
    },

    unsubscribe(sessionId) {
      inFlight.delete(sessionId)
      applies.delete(sessionId)
      io.unsubscribe(sessionId)
    },

    dropGone,
  }
}