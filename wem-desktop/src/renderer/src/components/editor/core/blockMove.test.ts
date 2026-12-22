/**
 * 块上下移动的落点（node --test 跑，不碰 DOM）：plan 只看树。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { planBlockMove } from './blockMove.ts'

function item(id: string, content: string, children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[], ordered = false): BlockNodeView {
  return { id, type: 'list', props: { ordered }, children }
}

function paragraph(id: string, content: string): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children: [] }
}

test('同层兄弟换位：往上排到前一块前面，往下排到后一块后面', () => {
  const tree = [paragraph('p1', '一'), paragraph('p2', '二'), paragraph('p3', '三')]
  assert.deepEqual(planBlockMove(tree, 'p2', 'up'), { kind: 'swap', blockId: 'p2', anchorId: 'p1', parent: undefined, after: false })
  assert.deepEqual(planBlockMove(tree, 'p2', 'down'), { kind: 'swap', blockId: 'p2', anchorId: 'p3', parent: undefined, after: true })
  assert.deepEqual(planBlockMove(tree, 'p1', 'up'), { kind: 'none' })
  assert.deepEqual(planBlockMove(tree, 'p3', 'down'), { kind: 'none' })
})

test('列表中间的项和兄弟换位；顶层列表的首项往上、尾项往下不动', () => {
  const tree = [list('L', [item('a', ''), item('b', ''), item('c', '')])]
  assert.deepEqual(planBlockMove(tree, 'b', 'up'), { kind: 'swap', blockId: 'b', anchorId: 'a', parent: 'L', after: false })
  assert.deepEqual(planBlockMove(tree, 'a', 'up'), { kind: 'none' })
  assert.deepEqual(planBlockMove(tree, 'c', 'down'), { kind: 'none' })
})

test('嵌套子列表的首项往上：挪进外层前一个兄弟项的子列表（没有就新建）', () => {
  const sub = list('sub', [item('x', '子')], true)
  const tree = [list('L', [item('a', '甲'), item('b', '乙', [sub])])]
  assert.deepEqual(planBlockMove(tree, 'x', 'up'), {
    kind: 'into',
    blockIds: ['x'],
    siblingId: 'a',
    existingListId: null,
    props: { ordered: true },
    position: 'end',
  })
  const withSub = [list('L', [item('a', '甲', [list('prev-sub', [item('m', '前')])]), item('b', '乙', [sub])])]
  assert.deepEqual(planBlockMove(withSub, 'x', 'up'), {
    kind: 'into',
    blockIds: ['x'],
    siblingId: 'a',
    existingListId: 'prev-sub',
    props: { ordered: true },
    position: 'end',
  })
})

test('嵌套子列表的尾项往下：挪进外层后一个兄弟项的子列表开头', () => {
  const sub = list('sub', [item('x', '子'), item('y', '孙')])
  const tree = [list('L', [item('a', '甲', [sub]), item('b', '乙')])]
  assert.deepEqual(planBlockMove(tree, 'y', 'down'), {
    kind: 'into',
    blockIds: ['y'],
    siblingId: 'b',
    existingListId: null,
    props: { ordered: false },
    position: 'start',
  })
})

test('外层没有前/后兄弟项：嵌套首项往上、嵌套尾项往下都不动', () => {
  const tree = [list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])]
  assert.deepEqual(planBlockMove(tree, 'x', 'up'), { kind: 'none' })
  assert.deepEqual(planBlockMove(tree, 'x', 'down'), { kind: 'none' })
})

test('嵌套子列表整个往上：它的项一起挪进前一个兄弟项的子列表', () => {
  const tree = [list('L', [item('a', '甲'), item('b', '乙', [list('sub', [item('x', '子'), item('y', '孙')])])])]
  assert.deepEqual(planBlockMove(tree, 'sub', 'up').kind, 'into')
  const plan = planBlockMove(tree, 'sub', 'up')
  assert.ok(plan.kind === 'into')
  assert.deepEqual(plan.blockIds, ['x', 'y'])
  assert.equal(plan.siblingId, 'a')
})
