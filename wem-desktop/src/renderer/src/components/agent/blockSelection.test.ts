import assert from 'node:assert/strict'
import { test } from 'node:test'
import { markdownToBlocks } from '../block/markdownToBlocks.ts'
import { markdownOfSelection, rangeIndices, selectedBlocks } from './blockSelection.ts'

const blocks = markdownToBlocks('第一段\n\n- 项\n\n> 引用\n\n```rust\nfn main() {}\n```\n')

test('选区是下标 a 到 b 之间的顶层块，两头都算，倒着拖也一样', () => {
  assert.deepEqual(rangeIndices(3, 1), [1, 3])
  assert.deepEqual(selectedBlocks(blocks, { anchor: 1, extent: 2 }).map((block) => block.type), ['list', 'blockquote'])
  assert.deepEqual(selectedBlocks(blocks, { anchor: 2, extent: 1 }).map((block) => block.type), ['list', 'blockquote'])
  assert.deepEqual(selectedBlocks(blocks, { anchor: 0, extent: 0 }).map((block) => block.type), ['paragraph'])
  assert.deepEqual(selectedBlocks(blocks, null), [])
})

test('复制：选中几块就把它们的源码用空行接起来，一块都没选给整条回复', () => {
  assert.equal(markdownOfSelection(blocks, { anchor: 0, extent: 1 }, '整条'), '第一段\n\n- 项')
  assert.equal(markdownOfSelection(blocks, { anchor: 2, extent: 3 }, '整条'), '> 引用\n\n```rust\nfn main() {}\n```')
  assert.equal(markdownOfSelection(blocks, null, '整条'), '整条')
})
