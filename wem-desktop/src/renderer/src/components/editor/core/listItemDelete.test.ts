/**
 * 删空列表项后光标落在哪（node --test 跑，不碰 DOM）：planListItemDelete 只看树，落点是它算出来的。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { removeBlock } from './BlockOperations.ts'
import { planListItemDelete } from './listItemDelete.ts'

function item(id: string, content: string, children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

function paragraph(id: string, content: string): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children: [] }
}

test('列表项开头往前删空项：删掉它，光标到前一项末尾', () => {
  const tree = [list('L', [item('a', '甲'), item('b', ''), item('c', '丙')])]
  const plan = planListItemDelete(tree, 'b', 'backward')
  assert.deepEqual(plan, { kind: 'delete', gone: 'b', cursor: { blockId: 'a', offset: 1 } })
  assert.deepEqual(removeBlock(tree, 'b'), [list('L', [item('a', '甲'), item('c', '丙')])])
})

test('顶层列表里唯一的一项：整个列表换成空段落，光标在段落里', () => {
  const tree = [paragraph('p', '上文'), list('L', [item('a', '')])]
  assert.deepEqual(planListItemDelete(tree, 'a', 'backward'), { kind: 'exit-list' })
})

test('嵌套列表里唯一的空项：连同子列表一起删，光标回到父项末尾', () => {
  const tree = [list('L', [item('a', '父', [list('inner', [item('b', '')])]), item('c', '丙')])]
  const plan = planListItemDelete(tree, 'b', 'backward')
  assert.deepEqual(plan, { kind: 'delete', gone: 'inner', cursor: { blockId: 'a', offset: 1 } })
  const after = removeBlock(tree, 'inner')
  assert.deepEqual(after, [list('L', [item('a', '父'), item('c', '丙')])])
})

test('带着子列表的空项往前删：不删，退一级', () => {
  const tree = [list('L', [item('a', '', [list('inner', [item('b', '子')])]), item('c', '丙')])]
  assert.deepEqual(planListItemDelete(tree, 'a', 'backward'), { kind: 'outdent' })
})

test('往前删列表的第一项：光标到列表前那一块的末尾；列表是文档第一块就到下一项开头', () => {
  const withParagraph = [paragraph('p', '上文'), list('L', [item('a', ''), item('b', '乙')])]
  assert.deepEqual(planListItemDelete(withParagraph, 'a', 'backward'), { kind: 'delete', gone: 'a', cursor: { blockId: 'p', offset: 2 } })
  const firstInDocument = [list('L', [item('a', ''), item('b', '乙')])]
  assert.deepEqual(planListItemDelete(firstInDocument, 'a', 'backward'), { kind: 'delete', gone: 'a', cursor: { blockId: 'b', offset: 0 } })
})

test('往后删空的中间项：光标到后一项开头；后面没有块就到前一项末尾', () => {
  const tree = [list('L', [item('a', '甲'), item('b', ''), item('c', '丙')])]
  assert.deepEqual(planListItemDelete(tree, 'b', 'forward'), { kind: 'delete', gone: 'b', cursor: { blockId: 'c', offset: 0 } })
  const lastInNested = [list('L', [item('a', '甲', [list('inner', [item('b', '子'), item('c', '')])])])]
  assert.deepEqual(planListItemDelete(lastInNested, 'c', 'forward'), {
    kind: 'delete',
    gone: 'c',
    cursor: { blockId: 'b', offset: 1 },
  })
})


