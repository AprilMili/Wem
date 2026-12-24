/**
 * 树的类型查找：前缀匹配、忽略大小写、从下一项找、绕回开头
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { typeaheadTarget } from './treeTypeahead.ts'

const NAMES = ['src', 'README.md', 'report.md', 'package.json', 'notes']

test('单个字母从当前项的下一个找起，找不到就绕回开头', () => {
  assert.equal(typeaheadTarget(NAMES, 0, 'r'), 1)
  assert.equal(typeaheadTarget(NAMES, 3, 'r'), 1)
  assert.equal(typeaheadTarget(NAMES, 4, 's'), 0)
})

test('继续敲第二个字母时，当前项仍匹配前缀就留在原地', () => {
  assert.equal(typeaheadTarget(NAMES, 1, 're'), 1)
  assert.equal(typeaheadTarget(NAMES, 2, 'rep'), 2)
  assert.equal(typeaheadTarget(NAMES, 1, 'rea'), 1)
})

test('忽略大小写；没有前缀匹配时返回 -1；空查询不跳', () => {
  assert.equal(typeaheadTarget(NAMES, -1, 'pack'), 3)
  assert.equal(typeaheadTarget(NAMES, 0, 'README'), 1)
  assert.equal(typeaheadTarget(NAMES, 0, 'zzz'), -1)
  assert.equal(typeaheadTarget(NAMES, 0, ''), -1)
})