/**
 * 把别处改过的树合到手里的旧树上（node --test 跑）：结果要和后端那一版深相等，
 * 没变的地方沿用旧树原来的对象（React 的 memo 才兜得住）。
 * 导入不带扩展名，加载前先挂 src/renderer/test/editorHarness.ts 的模块钩子。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
// 只为挂模块钩子
import '../../../../test/editorHarness.ts'

const { reconcileTrees } = await import('./reconcile.ts')

function p(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children }
}

function item(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

/** 后端每次交回的都是一整棵新对象：这里照它拷一份，模拟「值一样、身份全不同」 */
function fresh(blocks: BlockNodeView[]): BlockNodeView[] {
  return blocks.map((block) => ({ ...block, props: { ...block.props }, children: fresh(block.children) }))
}

test('只改了一段正文：没动的块还是原来的对象，改的那块是新对象', () => {
  const prev = [p('p1', '甲'), list('L', [item('a', '项一'), item('b', '项二')]), p('p3', '丙')]
  const next = fresh(prev)
  next[0] = { ...next[0]!, content: '甲改' }
  const merged = reconcileTrees(prev, next)
  assert.deepEqual(merged, next, '合完和后端那一版深相等')
  assert.notEqual(merged, prev, '根数组换了（下面的链路上来了）')
  assert.notEqual(merged[0], prev[0], '改了的块是新对象')
  assert.equal(merged[0]!.content, '甲改')
  assert.equal(merged[1], prev[1], '整个列表没动，连根带子项都是原来的')
  assert.equal(merged[2], prev[2], '后面的段落还是原来的对象')
})

test('值全一样、整棵都是新对象：整棵沿用旧树（连根数组）', () => {
  const prev = [p('p1', '甲'), list('L', [item('a', '项')])]
  const next = fresh(prev)
  const merged = reconcileTrees(prev, next)
  assert.equal(merged, prev, '根数组是同一个')
  assert.deepEqual(merged, next)
})

test('列表里换了一项：只有那一项和它的父列表是新的，另一个列表和其余块保持身份', () => {
  const prev = [
    list('L', [item('a', '项一'), item('b', '项二', [p('x', '子段')])]),
    list('M', [item('c', '项三')]),
    p('p1', '甲'),
  ]
  const next = fresh(prev)
  next[0]!.children[0] = { ...next[0]!.children[0]!, content: '项一改' }
  const merged = reconcileTrees(prev, next)
  assert.deepEqual(merged, next)
  assert.notEqual(merged[0], prev[0], '子项变了，列表块是新的')
  assert.notEqual(merged[0]!.children, prev[0]!.children, '子项数组是新的')
  assert.notEqual(merged[0]!.children[0], prev[0]!.children[0], '改了的那一项是新的')
  assert.equal(merged[0]!.children[1], prev[0]!.children[1], '另一项没动')
  assert.equal(merged[0]!.children[1]!.children, prev[0]!.children[1]!.children, '它的子数组也没动')
  assert.equal(merged[1], prev[1], '另一个列表没动')
  assert.equal(merged[2], prev[2], '段落没动')
})

test('增删、挪位置：结果和后端一致，没动到的子树还认得出来', () => {
  const prev = [p('p1', '甲'), p('p2', '乙'), list('L', [item('a', '项一')]), p('p3', '丙')]
  const next = fresh([list('L', [item('a', '项一')]), p('p1', '甲'), p('p2new', '新段'), p('p3', '丙')])
  const merged = reconcileTrees(prev, next)
  assert.deepEqual(merged, next, '删除、移动、插入都在结果里')
  assert.equal(merged[0], prev[2], '挪了位置的列表还是原来那个对象')
  assert.equal(merged[1], prev[0], '段落跟着原来的身份走')
  assert.equal(merged[3], prev[3])
  assert.equal(merged[2], next[2], '新来的块没有旧的，就用后端给的')
})

test('类型、属性、引用变了：那一个块是新的，连同层的邻居不受牵连', () => {
  const prev: BlockNodeView[] = [
    { id: 'h1', type: 'heading', content: '标题', props: { level: 1 }, children: [] },
    { ...p('p1', '文'), ref: 'r1' },
  ]
  const next = fresh(prev)
  next[0] = { ...next[0]!, type: 'paragraph', props: {} }
  const merged = reconcileTrees(prev, next)
  assert.deepEqual(merged, next)
  assert.notEqual(merged[0], prev[0], '类型变了是新对象')
  assert.equal(merged[1], prev[1], '属性（ref）没变的那块还是原来的')
  const nextRef = fresh(merged)
  nextRef[1] = { ...nextRef[1]!, ref: 'r2' }
  const mergedRef = reconcileTrees(merged, nextRef)
  assert.deepEqual(mergedRef, nextRef)
  assert.notEqual(mergedRef[1], merged[1], 'ref 变了是新对象')
  assert.equal(mergedRef[0], merged[0])
})

test('旧树是空的：新来的树原样交回，不多造一层对象', () => {
  const next = [p('p1', '甲'), p('p2', '乙')]
  assert.equal(reconcileTrees([], next), next)
})