/**
 * 列表缓存（node --test 跑，纯函数 + 假存储）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { LIST_CACHE_TTL_MS, createListCache, isStale } from './listCache.ts'

function memoryStorage(): { getItem(k: string): string | null; setItem(k: string, v: string): void; removeItem(k: string): void; map: Map<string, string> } {
  const map = new Map<string, string>()
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value)
    },
    removeItem: (key) => {
      map.delete(key)
    },
  }
}

test('存一取一：值原样回来，带上写入时刻；没有就是 null', () => {
  const cache = createListCache(memoryStorage())
  assert.equal(cache.read('k'), null)
  cache.write('k', [{ id: 'a', title: '第一条' }], 1000)
  assert.deepEqual(cache.read<Array<{ id: string }>>('k'), { at: 1000, value: [{ id: 'a', title: '第一条' }] })
  cache.remove('k')
  assert.equal(cache.read('k'), null)
})

test('DirectoryListing 里的 bigint 能往返（size_bytes 是 ts-rs 的 bigint）', () => {
  const cache = createListCache(memoryStorage())
  const listing = { entries: [{ path: 'L:/a.rs', size_bytes: 504n, is_directory: false }], has_more: false }
  cache.write('fs', listing, 5)
  const back = cache.read<typeof listing>('fs')
  assert.equal(back?.value.entries[0].size_bytes, 504n)
  assert.equal(typeof back?.value.entries[0].size_bytes, 'bigint')
})

test('坏数据当没有缓存：不是 JSON、形状不对、没有时刻、没存过', () => {
  const storage = memoryStorage()
  const cache = createListCache(storage)
  for (const raw of ['not json', '[]', '{"value":[1]}', '{"at":"x","value":[1]}', '{"at":1}']) {
    storage.setItem('bad', raw)
    assert.equal(cache.read('bad'), null, raw)
  }
  assert.equal(createListCache(null).read('k'), null, '没有存储口（node 里）')
  createListCache(null).write('k', [1])
})

test('过期判定：TTL 内是新的，超过才算旧（边界那一毫秒不算旧）', () => {
  assert.equal(isStale(0, LIST_CACHE_TTL_MS), false)
  assert.equal(isStale(0, LIST_CACHE_TTL_MS + 1), true)
})
