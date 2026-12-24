import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  INPUT_HISTORY_KEY,
  INPUT_HISTORY_LIMIT,
  loadInputHistory,
  parseInputHistory,
  pushInputHistory,
  saveInputHistory,
} from './inputHistory.ts'

test('坏掉的原文（不是 JSON、不是数组）读成空历史，不抛', () => {
  assert.deepEqual(parseInputHistory(null), [])
  assert.deepEqual(parseInputHistory('{"oops":1}'), [])
  assert.deepEqual(parseInputHistory('not json'), [])
  assert.deepEqual(parseInputHistory('null'), [])
  assert.deepEqual(parseInputHistory('"a"'), [])
})

test('数组里混进非字符串：只留字符串，顺序不变', () => {
  assert.deepEqual(parseInputHistory(JSON.stringify(['甲', 7, { 不是: '字符串' }, null, '乙'])), ['甲', '乙'])
})

test('多的历史只留最后 50 条', () => {
  const long = Array.from({ length: INPUT_HISTORY_LIMIT + 5 }, (_, index) => `第 ${index} 句`)
  const parsed = parseInputHistory(JSON.stringify(long))
  assert.equal(parsed.length, INPUT_HISTORY_LIMIT)
  assert.equal(parsed[0], '第 5 句')
  assert.equal(parsed.at(-1), `第 ${INPUT_HISTORY_LIMIT + 4} 句`)
})

test('追加：同一句挪到最末，超过上限丢最旧的，返回新数组', () => {
  const before = ['甲', '乙']
  const after = pushInputHistory(before, '甲')
  assert.deepEqual(after, ['乙', '甲'])
  assert.deepEqual(before, ['甲', '乙'], '不改传入的那份')
  let grown: string[] = []
  for (let index = 0; index < INPUT_HISTORY_LIMIT; index++) grown = pushInputHistory(grown, `第 ${index} 句`)
  const capped = pushInputHistory(grown, '新的一句')
  assert.equal(capped.length, INPUT_HISTORY_LIMIT)
  assert.equal(capped[0], '第 1 句')
  assert.equal(capped.at(-1), '新的一句')
})

test('存储读写：读不到就是空；写失败只留痕不抛', () => {
  const store = new Map<string, string>()
  const storage = {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => {
      store.set(key, value)
    },
  }
  assert.deepEqual(loadInputHistory(storage), [])
  saveInputHistory(storage, ['甲'])
  assert.equal(store.get(INPUT_HISTORY_KEY), JSON.stringify(['甲']))
  assert.deepEqual(loadInputHistory(storage), ['甲'])

  const broken = {
    getItem: (): string => {
      throw new Error('存储被禁')
    },
    setItem: (): void => {
      throw new Error('配额满了')
    },
  }
  assert.deepEqual(loadInputHistory(broken), [])
  assert.doesNotThrow(() => saveInputHistory(broken, ['甲']))
  assert.deepEqual(loadInputHistory(null), [])
})
