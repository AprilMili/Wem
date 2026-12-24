/**
 * 跨块选区算出的块（node --test 跑）：从锚点到焦点按文档顺序，容器块也算在里面。
 * 导入不带扩展名，加载前先挂 src/renderer/test/editorHarness.ts 的模块钩子。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
// 只为挂模块钩子
import '../../../../test/editorHarness.ts'

const { getSelectedBlockIds, getSelectedBlockIdsSet } = await import('./EditorSelection.ts')

function p(id: string): BlockNodeView {
  return { id, type: 'paragraph', content: '', props: {}, children: [] }
}

function item(id: string, children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content: '', props: {}, children }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

const tree = [p('p1'), list('L', [item('a', [list('sub', [item('x')])]), item('b')]), p('p2')]
const selection = (anchorBlockId: string, focusBlockId: string) => ({ anchorBlockId, anchorOffset: 0, focusBlockId, focusOffset: 0 })

test('选区覆盖的块按文档顺序从锚点到焦点，装着它们的列表容器也在里面；反着选结果一样', () => {
  assert.deepEqual(getSelectedBlockIds(tree, selection('p1', 'x')), ['p1', 'L', 'a', 'sub', 'x'])
  assert.deepEqual(getSelectedBlockIds(tree, selection('x', 'p1')), ['p1', 'L', 'a', 'sub', 'x'])
})

test('从列表项开始选：不带装它的列表；锚点或焦点不在树里就什么都没选', () => {
  assert.deepEqual(getSelectedBlockIds(tree, selection('a', 'p2')), ['a', 'sub', 'x', 'b', 'p2'])
  assert.deepEqual(getSelectedBlockIds(tree, selection('nope', 'p2')), [])
  assert.deepEqual(getSelectedBlockIds(tree, selection('p1', 'nope')), [])
})

test('选区集合给块容器做 O(1) 判断；没有选区就是空集合', () => {
  assert.deepEqual(getSelectedBlockIdsSet(tree, selection('a', 'x')), new Set(['a', 'sub', 'x']))
  assert.deepEqual(getSelectedBlockIdsSet(tree, null), new Set())
})