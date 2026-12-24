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

/** 缓存键都在这个前缀下：清理只扫这一类，别的 localStorage 键（布局偏好、文件夹列表）不动 */
export const LIST_CACHE_PREFIX = 'wem-cache:'

/**
 * 缓存总量上限。每次展开目录、换文件夹、切知识库都写一条，只增不减会把
 * localStorage 配额撑满；配额满了以后所有写都静默失败，SWR 的「立刻画出来」整条失效。
 * 2 MiB 给目录、文档、会话列表共用，剩下的配额留给别的本地偏好。
 * 量按 UTF-16 码元（每个字符 2 字节）算，与浏览器给 localStorage 记账的口径一致。
 */
export const LIST_CACHE_MAX_BYTES = 2 * 1024 * 1024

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
  /** 能枚举全部键时，写后按总量收掉最旧的；没有枚举能力的存储口就只增（测试替身可不给） */
  keys?(): string[]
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

export function createListCache(
  storage: CacheStorage | null,
  maxBytes: number = LIST_CACHE_MAX_BYTES,
): ListCache {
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
        return
      }
      prune(storage, key, maxBytes)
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

/** 写后按总量收旧：只扫缓存前缀，刚写入的那条留着不动 */
function prune(storage: CacheStorage, keep: string, maxBytes: number): void {
  if (storage.keys === undefined) return
  const entries: Array<{ key: string; at: number; bytes: number }> = []
  let total = 0
  for (const name of storage.keys()) {
    if (!name.startsWith(LIST_CACHE_PREFIX)) continue
    let raw: string | null
    try {
      raw = storage.getItem(name)
    } catch {
      continue
    }
    if (raw === null) continue
    const bytes = (raw.length + name.length) * 2
    total += bytes
    entries.push({ key: name, at: storedAt(raw), bytes })
  }
  if (total <= maxBytes) return
  // 解不开的（at=0）先清，其余从最旧的清起；刚写入的那条留到最后也不动
  entries.sort((a, b) => a.at - b.at)
  for (const entry of entries) {
    if (total <= maxBytes) break
    if (entry.key === keep) continue
    try {
      storage.removeItem(entry.key)
    } catch {
      continue
    }
    total -= entry.bytes
  }
}

function storedAt(raw: string): number {
  try {
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed === 'object' && parsed !== null && 'at' in parsed) {
      const at = (parsed as { at?: unknown }).at
      if (typeof at === 'number' && Number.isFinite(at)) return at
    }
  } catch {
    // 坏数据：当最旧
  }
  return 0
}

/** 应用里用的那个：localStorage；node 测试里没有就是空壳 */
const browserStorage: CacheStorage | null =
  typeof localStorage === 'undefined'
    ? null
    : {
        getItem: (key) => localStorage.getItem(key),
        setItem: (key, value) => localStorage.setItem(key, value),
        removeItem: (key) => localStorage.removeItem(key),
        keys: () => {
          const keys: string[] = []
          for (let index = 0; index < localStorage.length; index++) {
            const key = localStorage.key(index)
            if (key !== null) keys.push(key)
          }
          return keys
        },
      }

export const listCache = createListCache(browserStorage)

/** 缓存键：都在一个前缀下，清理时按前缀扫 */
export const CACHE_KEYS = {
  sessions: 'wem-cache:sessions',
  dir: (folder: string, path: string): string => `wem-cache:fs:${folder}::${path}`,
  docs: (personalDir: string): string => `wem-cache:docs:${personalDir}`,
} as const
