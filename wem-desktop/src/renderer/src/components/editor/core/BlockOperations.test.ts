/**
 * 块树的纯操作（node --test 跑，不碰 DOM）：查找、定位的合法性、插入、删除、更新、移动。
 * 没动过的子树要保持原引用，React 靠这个跳过重渲染，这里也钉住。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import {
  findBlockById,
  findNextBlock,
  findPrevBlock,
  flattenTree,
  insertAfter,
  insertAsLastChild,
  insertBefore,
  moveSubtree,
  parentOf,
  placeNode,
  removeBlock,
  removeBlocks,
  replaceBlockInTree,
  updateBlockInTree,
} from './BlockOperations.ts'

function p(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children }
}

function item(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

function heading(id: string, content: string, level = 1): BlockNodeView {
  return { id, type: 'heading', content, props: { level }, children: [] }
}

function code(id: string, content: string): BlockNodeView {
  return { id, type: 'code_block', content, props: { language: 'plaintext' }, children: [] }
}

const ids = (blocks: BlockNodeView[]): string[] => flattenTree(blocks).map((block) => block.id)
const idOf = (block: BlockNodeView | null): string | null => block?.id ?? null

test('深度优先先序排平：父块在自己的子块前面；按 ID 找得到嵌套的块', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])]), item('b', '乙')]), p('p2', '二')]
  assert.deepEqual(ids(tree), ['p1', 'L', 'a', 'sub', 'x', 'b', 'p2'])
  assert.equal(findBlockById(tree, 'x'), tree[1].children[0].children[0].children[0])
  assert.equal(findBlockById(tree, 'nope'), null)
})

test('前后块跳过列表容器：列表第一项的前一块是列表上面那段，最后一项的后一块是列表下面那段', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])]), item('b', '乙')]), p('p2', '二')]
  assert.equal(idOf(findPrevBlock(tree, 'a')), 'p1')
  assert.equal(idOf(findNextBlock(tree, 'a')), 'x')
  assert.equal(idOf(findPrevBlock(tree, 'x')), 'a')
  assert.equal(idOf(findNextBlock(tree, 'x')), 'b')
  assert.equal(idOf(findPrevBlock(tree, 'p2')), 'b')
  assert.equal(idOf(findNextBlock(tree, 'p2')), null)
  assert.equal(idOf(findPrevBlock(tree, 'p1')), null)
  assert.equal(idOf(findNextBlock(tree, 'nope')), null)
})

test('父块：文档根下的块没有父块，嵌套的交回装它的那块', () => {
  const tree = [list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])]
  assert.equal(parentOf(tree, 'L'), null)
  assert.equal(parentOf(tree, 'x'), tree[0].children[0].children[0])
  assert.equal(parentOf(tree, 'nope'), null)
})

test('placeNode 放不了就交回 null：父块不存在、父块装不下这种子块、锚点不是那个父块自己的孩子', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲')])]
  assert.equal(placeNode(tree, p('n'), { parent: 'nope' }), null)
  assert.equal(placeNode(tree, p('n'), { parent: 'p1' }), null, '段落不装子块')
  assert.equal(placeNode(tree, p('n'), { parent: 'L' }), null, '列表只装列表项')
  assert.equal(placeNode(tree, p('n'), { parent: 'L', after: 'p1' }), null, 'p1 不是列表的孩子')
  assert.equal(placeNode(tree, item('n'), { after: 'a' }), null, 'a 不在文档根下')
})

test('placeNode 的落点：after 和 before 都给时 after 优先；都不给排到最后；锚点找不到原样交回', () => {
  const tree = [p('p1', '一'), p('p2', '二'), p('p3', '三')]
  assert.deepEqual(placeNode(tree, p('n'), { after: 'p1', before: 'p3' }), [p('p1', '一'), p('n'), p('p2', '二'), p('p3', '三')])
  assert.deepEqual(placeNode(tree, p('n'), { before: 'p2' }), [p('p1', '一'), p('n'), p('p2', '二'), p('p3', '三')])
  assert.deepEqual(placeNode(tree, p('n'), {}), [p('p1', '一'), p('p2', '二'), p('p3', '三'), p('n')])
  assert.equal(placeNode(tree, p('n'), { after: 'nope' }), tree)
  assert.deepEqual(placeNode([list('L', [item('a', '甲')])], p('n'), { parent: 'a' }), [list('L', [item('a', '甲', [p('n')])])])
})

test('插到前、插到后、当最后一个子块；放不了时交回原来的树', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲')])]
  assert.deepEqual(insertAfter(tree, 'p1', p('n')), [p('p1', '一'), p('n'), tree[1]])
  assert.deepEqual(insertBefore(tree, 'L', p('n')), [p('p1', '一'), p('n'), tree[1]])
  assert.deepEqual(insertAsLastChild(tree, 'a', p('n')), [tree[0], list('L', [item('a', '甲', [p('n')])])])
  assert.equal(insertAfter(tree, 'nope', p('n')), tree)
  assert.equal(insertAsLastChild(tree, 'p1', p('n')), tree)
})

test('删块连子树一起删；没动过的子树保持原引用；没东西可删交回同一个数组', () => {
  const kept = p('p2', '二')
  const tree = [list('L', [item('a', '甲', [list('sub', [item('x', '子')])]), item('b', '乙')]), kept]
  const after = removeBlock(tree, 'a')
  assert.deepEqual(after, [list('L', [item('b', '乙')]), kept])
  assert.equal(after[1], kept)
  assert.equal(removeBlock(tree, 'nope'), tree)
  assert.deepEqual(removeBlocks(tree, new Set(['x', 'b'])), [list('L', [item('a', '甲', [list('sub', [])])]), kept])
})

test('updateBlockInTree：给了的键才改，content 给 undefined 是删掉这个键，props 是整个换掉；找不到交回原来的树', () => {
  const tree = [heading('h1', '标题', 2), code('c1', 'x')]
  const after = updateBlockInTree(tree, 'h1', { content: undefined })
  assert.deepEqual(after, [{ id: 'h1', type: 'heading', props: { level: 2 }, children: [] }, tree[1]])
  assert.equal('content' in after[0], false)
  assert.equal(after[1], tree[1])
  assert.deepEqual(updateBlockInTree(tree, 'h1', { type: 'paragraph', props: {} }), [p('h1', '标题'), tree[1]])
  assert.deepEqual(updateBlockInTree(tree, 'c1', { ref: 'ref-1' }), [tree[0], { ...code('c1', 'x'), ref: 'ref-1' }])
  assert.equal(updateBlockInTree(tree, 'nope', { content: 'x' }), tree)
})

test('replaceBlockInTree 整块换掉；moveSubtree 挪不动就交回 null', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])]
  assert.deepEqual(replaceBlockInTree(tree, 'p1', code('p1', 'x')), [code('p1', 'x'), tree[1]])
  assert.equal(moveSubtree(tree, 'p1', { parent: 'L', after: 'a' }), null, '列表装不下段落')
  assert.equal(moveSubtree(tree, 'a', { after: 'x' }), null, '锚点在自己的子树里')
  assert.equal(moveSubtree(tree, 'a', { after: 'a' }), null, '锚点是它自己')
  assert.equal(moveSubtree(tree, 'nope', {}), null)
  assert.deepEqual(moveSubtree(tree, 'p1', { after: 'L' }), [tree[1], tree[0]])
  assert.deepEqual(moveSubtree(tree, 'x', { parent: 'L', after: 'a' }), [tree[0], list('L', [item('a', '甲', [list('sub', [])]), item('x', '子')])])
})