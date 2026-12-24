import assert from 'node:assert/strict'
import { test } from 'node:test'
import { clampSelection, filterByLabel, stepSelection } from './commandList.ts'

test('空列表上下键停在下标 0，不走成负数', () => {
  assert.equal(stepSelection(0, 1, 0), 0)
  assert.equal(stepSelection(0, -1, 0), 0)
  assert.equal(clampSelection(5, 0), 0)
})

test('上下键夹在首尾；列表变短后原来的选中项被夹回最后一项', () => {
  assert.equal(stepSelection(0, 1, 3), 1)
  assert.equal(stepSelection(2, 1, 3), 2)
  assert.equal(stepSelection(0, -1, 3), 0)
  assert.equal(clampSelection(4, 2), 1)
  assert.equal(clampSelection(-1, 2), 0)
})

test('过滤：大小写不敏感、两边空白不算，空查询原样返回', () => {
  const items = [{ label: '新建文档' }, { label: 'Assistant' }, { label: '对话' }]
  assert.deepEqual(filterByLabel(items, '  '), items)
  assert.deepEqual(filterByLabel(items, 'assist'), [{ label: 'Assistant' }])
  assert.deepEqual(filterByLabel(items, ' 文档 '), [{ label: '新建文档' }])
  assert.deepEqual(filterByLabel(items, '没有'), [])
})