/**
 * 文档树里文件夹的折叠状态：默认展开，折起来记在按知识库根分的模块级表里
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isFolderCollapsed, setFolderCollapsed } from './documentFolderFold.ts'

test('默认展开；折起来后一直是折起的，再展开就清掉', () => {
  const root = 'L:\\proj\\WemNotes'
  assert.equal(isFolderCollapsed(root, '资料/读书'), false)
  setFolderCollapsed(root, '资料/读书', true)
  assert.equal(isFolderCollapsed(root, '资料/读书'), true, '不靠组件 state 撑着')
  assert.equal(isFolderCollapsed(root, '资料'), false, '只折了那一个文件夹，它的父级照旧展开')
  setFolderCollapsed(root, '资料/读书', false)
  assert.equal(isFolderCollapsed(root, '资料/读书'), false)
})

test('按知识库根分别记：同一个文件夹路径在别的库、别的库的别处互不影响', () => {
  setFolderCollapsed('L:\\a\\notes', '资料', true)
  assert.equal(isFolderCollapsed('L:\\b\\notes', '资料'), false)
  assert.equal(isFolderCollapsed('L:\\a\\notes', '归档'), false)
  setFolderCollapsed('L:\\a\\notes', '资料', false)
  assert.equal(isFolderCollapsed('L:\\a\\notes', '资料'), false)
})
