/**
 * 列表缓存 — stale-while-revalidate 的「stale」那一半
 *
 * 会话列表、文件树、文档树上一次的结果存 localStorage：启动时先拿它立刻画出来，
 * 后台请求回来再静默替换。每条带写入时刻；超过 TTL 就只当占位（画出来但淡着，
 * 表示在刷新）。读不出来（没有、坏了、形状不对）一律当没有缓存，不猜。
 *
 * 文件树的目录项里有 bigint（size_bytes，ts-rs 生成的）：JSON 直接序列化会抛，
 * 编解码时把 bigint 转成一个带标记的字符串对象，读回来再还原。
 */

export const LIST_CACHE_TTL_MS = 5 * 60_000

export interface CachedList<T> {
  /** 写入时刻（Date.now()） */
  at: number
  value: T
}

export function isStale(at: number, now: number = Date.now()): boolean {
  return now - at > LIST_CACHE_TTL_MS
}

/** 存一取一的存储口（localStorage 的接口很小，抽出来只为了测试里换假的） */
export interface CacheStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
  removeItem(key: string): void
}

interface BigIntMarker {
  $bigint: string
}

function encode(value: unknown): string {
  return JSON.stringify(value, (_key, item: unknown) =>
    typeof item === 'bigint' ? ({ $bigint: item.toString() } satisfies BigIntMarker) : item,
  )
}

function decode(raw: string): unknown {
  return JSON.parse(raw, (_key, item: unknown) => {
    if (typeof item === 'object' && item !== null && '$bigint' in item) {
      const text = (item as BigIntMarker).$bigint
      if (typeof text === 'string' && /^-?\d+$/.test(text)) return BigInt(text)
    }
    return item
  })
}

export interface ListCache {
  read<T>(key: string): CachedList<T> | null
  write<T>(key: string, value: T, now?: number): void
  remove(key: string): void
}

export function createListCache(storage: CacheStorage | null): ListCache {
  return {
    read<T>(key: string): CachedList<T> | null {
      if (storage === null) return null
      let raw: string | null
      try {
        raw = storage.getItem(key)
      } catch {
        return null
      }
      if (raw === null) return null
      try {
        const parsed: unknown = decode(raw)
        if (typeof parsed !== 'object' || parsed === null) return null
        const { at, value } = parsed as { at?: unknown; value?: unknown }
        if (typeof at !== 'number' || !Number.isFinite(at) || value === undefined) return null
        return { at, value: value as T }
      } catch {
        // 坏数据（手改过、旧格式）：当没有缓存
        return null
      }
    },

    write<T>(key: string, value: T, now: number = Date.now()): void {
      if (storage === null) return
      try {
        storage.setItem(key, encode({ at: now, value }))
      } catch {
        // 存不进去（配额满、隐私模式）不影响当前这一屏：这次只是不缓存
      }
    },

    remove(key: string): void {
      if (storage === null) return
      try {
        storage.removeItem(key)
      } catch {
        // 同上
      }
    },
  }
}

/** 应用里用的那个：localStorage；node 测试里没有就是空壳 */
const browserStorage: CacheStorage | null =
  typeof localStorage === 'undefined'
    ? null
    : {
        getItem: (key) => localStorage.getItem(key),
        setItem: (key, value) => localStorage.setItem(key, value),
        removeItem: (key) => localStorage.removeItem(key),
      }

export const listCache = createListCache(browserStorage)

/** 缓存键：都在一个前缀下，清理时按前缀扫 */
export const CACHE_KEYS = {
  sessions: 'wem-cache:sessions',
  dir: (folder: string, path: string): string => `wem-cache:fs:${folder}::${path}`,
  docs: (personalDir: string): string => `wem-cache:docs:${personalDir}`,
} as const
