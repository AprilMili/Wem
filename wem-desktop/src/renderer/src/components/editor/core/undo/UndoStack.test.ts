/**
 * 前端撤销栈（node --test 跑，不碰 DOM）：正文变更按块防抖合并，结构操作存整棵树的快照。
 * 防抖窗口用 node:test 的假时钟拨，不等真时间。
 */
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { UndoStack } from './UndoStack.ts'

function p(id: string, content: string): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children: [] }
}

const DEBOUNCE_MS = 800

test('同一块在防抖窗口里连着改合成一条：撤销回到第一次改之前，重做到最后一次之后', (t: TestContext) => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const stack = new UndoStack()
  stack.pushContent('p1', 'a', '')
  stack.pushContent('p1', 'ab', 'a')
  stack.pushContent('p1', 'abc', 'ab')
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p1', content: '' })
  assert.deepEqual(stack.popRedo(), { type: 'content', blockId: 'p1', content: 'abc' })
})

test('防抖窗口过了再改是新的一条；换一块也先结掉上一块的合并', (t: TestContext) => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const stack = new UndoStack()
  stack.pushContent('p1', 'a', '')
  t.mock.timers.tick(DEBOUNCE_MS)
  stack.pushContent('p1', 'ab', 'a')
  stack.pushContent('p2', 'x', '')
  stack.pushContent('p2', 'xy', 'x')
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p2', content: '' })
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p1', content: 'a' })
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p1', content: '' })
  assert.equal(stack.popUndo(), null)
})

test('结构操作存改前改后两棵树：撤销换回改前的树并带上光标所在的块，重做换回改后的树', () => {
  const stack = new UndoStack()
  const before = [p('p1', '一')]
  const after = [p('p1', '一'), p('p2', '二')]
  stack.pushStructural(before, after, 'p2')
  assert.deepEqual(stack.popUndo(), { type: 'structural', tree: before, focusBlockId: 'p2' })
  assert.deepEqual(stack.popRedo(), { type: 'structural', tree: after })
  assert.deepEqual(stack.popUndo(), { type: 'structural', tree: before, focusBlockId: 'p2' })
})

test('有了新改动，重做栈就清空；栈空时撤销、重做都是 null', () => {
  const stack = new UndoStack()
  stack.pushContent('p1', 'a', '')
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p1', content: '' })
  stack.pushContent('p1', 'b', '')
  assert.equal(stack.popRedo(), null, '撤销过一次又改了：旧的 redo 没了')
  assert.deepEqual(stack.popUndo(), { type: 'content', blockId: 'p1', content: '' })
  assert.equal(stack.popUndo(), null)
  assert.deepEqual(stack.popRedo(), { type: 'content', blockId: 'p1', content: 'b' })
  assert.equal(stack.popRedo(), null)
})

test('栈上限 64 条：再压一条丢最旧的', () => {
  const stack = new UndoStack()
  for (let i = 0; i <= 64; i++) stack.pushContent(`b${i}`, 'x', '')
  const undone = Array.from({ length: 64 }, () => stack.popUndo())
  assert.deepEqual(undone[0], { type: 'content', blockId: 'b64', content: '' })
  assert.deepEqual(undone[63], { type: 'content', blockId: 'b1', content: '' })
  assert.equal(stack.popUndo(), null)
})

test('clear 之后撤销、重做都是空的', () => {
  const stack = new UndoStack()
  stack.pushContent('p1', 'a', '')
  stack.pushStructural([p('p1', 'a')], [p('p1', 'b')])
  stack.clear()
  assert.equal(stack.popUndo(), null)
  assert.equal(stack.popRedo(), null)
})