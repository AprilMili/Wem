/**
 * 工作台知识库区块的折叠状态：默认展开，折起来记在模块级表里（卸载 / 切视图回来还在）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isKnowledgeCollapsed, setKnowledgeCollapsed } from './workspaceKnowledgeFold.ts'

test('默认展开；折起来后一直是折起的，再展开就清掉', () => {
  const root = 'L:\\proj\\WemNotes'
  assert.equal(isKnowledgeCollapsed(root), false)
  setKnowledgeCollapsed(root, true)
  assert.equal(isKnowledgeCollapsed(root), true)
  assert.equal(isKnowledgeCollapsed(root), true, '重复读还是折起的：不靠组件 state 撑着')
  setKnowledgeCollapsed(root, false)
  assert.equal(isKnowledgeCollapsed(root), false)
})

test('按知识库根分别记：折了一个不影响别的工作台 / 别的库', () => {
  setKnowledgeCollapsed('L:\\a\\notes', true)
  assert.equal(isKnowledgeCollapsed('L:\\b\\notes'), false)
  setKnowledgeCollapsed('L:\\a\\notes', false)
})
