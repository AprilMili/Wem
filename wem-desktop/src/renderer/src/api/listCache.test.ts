/**
 * 列表缓存（node --test 跑，纯函数 + 假存储）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { LIST_CACHE_TTL_MS, createListCache, isStale } from './listCache.ts'

function memoryStorage(): {
  getItem(k: string): string | null
  setItem(k: string, v: string): void
  removeItem(k: string): void
  keys(): string[]
  map: Map<string, string>
} {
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
    keys: () => [...map.keys()],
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

test('总量超上限：写新的就收掉最旧的，刚写入的那个留着；别的键不动', () => {
  const storage = memoryStorage()
  storage.setItem('wem-folders', '不该被清掉')
  const cache = createListCache(storage, 200)
  cache.write('wem-cache:fs:a', { entries: ['a'.repeat(40)] }, 1)
  cache.write('wem-cache:fs:b', { entries: ['b'.repeat(40)] }, 2)
  cache.write('wem-cache:fs:c', { entries: ['c'.repeat(40)] }, 3)
  assert.equal(cache.read('wem-cache:fs:c')?.at, 3)
  assert.ok(cache.read('wem-cache:fs:a') === null, '最旧的那条该被收掉')
  assert.equal(storage.map.get('wem-folders'), '不该被清掉')
})

test('缓存里的坏数据（解不开）在收旧时顺手清掉；只有一条时也保住刚写的', () => {
  const storage = memoryStorage()
  storage.setItem('wem-cache:gone', '{坏掉的')
  const cache = createListCache(storage, 40)
  cache.write('wem-cache:fs:only', { text: 'x'.repeat(80) }, 5)
  assert.equal(storage.map.has('wem-cache:gone'), false)
  assert.equal(cache.read<{ text: string }>('wem-cache:fs:only')?.value.text.length, 80)
})
