/**
 * 列表项缩进/反缩进的落点（node --test 跑，不碰 DOM）：plan 只看树。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { planListItemIndent, planListItemOutdent } from './listIndent.ts'

function item(id: string, content: string, children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[], ordered = false): BlockNodeView {
  return { id, type: 'list', props: { ordered }, children }
}

function paragraph(id: string, content: string): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children: [] }
}

test('Tab：前一项没有子列表 → 在它下面新建子列表，选中的项挪进去', () => {
  const tree = [list('L', [item('a', '甲'), item('b', '乙')])]
  assert.deepEqual(planListItemIndent(tree, ['b']), {
    kind: 'create',
    previousId: 'a',
    props: { ordered: false },
    itemIds: ['b'],
  })
})

test('Tab：前一项末尾已有子列表 → 并进那个子列表，不再新建', () => {
  const sub = list('sub', [item('x', '子')], true)
  const tree = [list('L', [item('a', '甲', [sub]), item('b', '乙')])]
  assert.deepEqual(planListItemIndent(tree, ['b']), { kind: 'join', listId: 'sub', itemIds: ['b'] })
})

test('Tab：第一项不缩；跨列表或不相邻的选区不缩', () => {
  const tree = [list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙')])]
  assert.deepEqual(planListItemIndent(tree, ['a']), { kind: 'none' })
  assert.deepEqual(planListItemIndent(tree, ['b', 'c']).kind, 'create')
  const spread = [list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙'), item('d', '丁')])]
  assert.deepEqual(planListItemIndent(spread, ['b', 'd']), { kind: 'none' })
  const twoLists = [list('L', [item('a', '甲')]), list('M', [item('b', '乙')])]
  assert.deepEqual(planListItemIndent(twoLists, ['a', 'b']), { kind: 'none' })
})

test('Tab：多选相邻项一起缩，顺序按列表里的来', () => {
  const tree = [list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙')])]
  assert.deepEqual(planListItemIndent(tree, ['c', 'b']), {
    kind: 'create',
    previousId: 'a',
    props: { ordered: false },
    itemIds: ['b', 'c'],
  })
})

test('Shift+Tab：嵌套的项挪到外层列表项后面；顶层列表交给退出列表', () => {
  const nested = [list('L', [item('a', '甲', [list('sub', [item('x', '子'), item('y', '孙')])]), item('b', '乙')])]
  assert.deepEqual(planListItemOutdent(nested, ['x', 'y']), {
    kind: 'lift',
    itemIds: ['x', 'y'],
    afterId: 'a',
    parent: 'L',
  })
  const top = [paragraph('p', '上文'), list('L', [item('a', '甲')])]
  assert.deepEqual(planListItemOutdent(top, ['a']), { kind: 'exit', itemIds: ['a'] })
})
