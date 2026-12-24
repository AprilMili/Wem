/**
 * 两棵树共用的排序：文件夹在前，其余自然序、忽略大小写
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { compareTreeEntries, sortedTreeEntries } from './treeOrder.ts'

test('文件夹在前，文件在后；同类里自然序 file2 在 file10 前', () => {
  const sorted = sortedTreeEntries([
    { name: 'file10.txt', isFolder: false },
    { name: 'file2.txt', isFolder: false },
    { name: 'z-folder', isFolder: true },
    { name: 'a-folder', isFolder: true },
    { name: 'README.md', isFolder: false },
  ])
  assert.deepEqual(
    sorted.map((entry) => entry.name),
    ['a-folder', 'z-folder', 'file2.txt', 'file10.txt', 'README.md'],
  )
})

test('忽略大小写排序，只差大小写时按原样大小写破平', () => {
  assert.ok(compareTreeEntries({ name: 'beta', isFolder: false }, { name: 'Alpha', isFolder: false }) > 0)
  assert.ok(compareTreeEntries({ name: 'Alpha', isFolder: false }, { name: 'alpha', isFolder: false }) < 0)
  assert.equal(compareTreeEntries({ name: 'same', isFolder: false }, { name: 'same', isFolder: false }), 0)
})

test('排序不修改传入数组', () => {
  const input = [
    { name: 'b', isFolder: false },
    { name: 'a', isFolder: false },
  ]
  const sorted = sortedTreeEntries(input)
  assert.deepEqual(input.map((entry) => entry.name), ['b', 'a'])
  assert.deepEqual(sorted.map((entry) => entry.name), ['a', 'b'])
})