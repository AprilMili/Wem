/**
 * 撤销/重做的落盘计划（node --test 跑）：从当前的树变成目标树，后端要依次做哪几步。
 * 顺序是先删、再改、再插、最后挪；每一步的位置按前面几步做完之后的树来算。
 * 导入不带扩展名，加载前先挂 src/renderer/test/editorHarness.ts 的模块钩子。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
// 只为挂模块钩子
import '../../../../test/editorHarness.ts'

const { planReplay } = await import('./replay.ts')

function p(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children }
}

function item(id: string, content = ''): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children: [] }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

test('只改正文：一步 update，不带属性', () => {
  assert.deepEqual(planReplay([p('p1', 'a'), p('p2', 'b')], [p('p1', 'a'), p('p2', 'c')]), [
    { kind: 'update', blockId: 'p2', change: { content: 'c' } },
  ])
})

test('属性变了才发：设的发 set_props，没了的发 remove_props，正文清掉发 null', () => {
  const current: BlockNodeView[] = [{ id: 'h1', type: 'heading', content: '标题', props: { level: 1, foo: 'x' }, children: [] }]
  const target: BlockNodeView[] = [{ id: 'h1', type: 'heading', props: { level: 2 }, children: [] }]
  assert.deepEqual(planReplay(current, target), [
    { kind: 'update', blockId: 'h1', change: { content: null, set_props: { level: 2 }, remove_props: ['foo'] } },
  ])
  assert.deepEqual(planReplay(current, current), [])
})

test('删一个块：只删最上面的那个，子块跟着走', () => {
  assert.deepEqual(planReplay([list('L', [item('a', '甲'), item('b', '乙')]), p('p1', '一')], [p('p1', '一')]), [
    { kind: 'delete', blockId: 'L' },
  ])
})

test('新块插在中间：锚点是它在目标里的前一个兄弟，后面现在就有的兄弟也带上；排在最前面时只锚到后一个兄弟', () => {
  assert.deepEqual(planReplay([p('p1', '一'), p('p3', '三')], [p('p1', '一'), p('p2', '二'), p('p3', '三')]), [
    { kind: 'insert', at: { parent: undefined, after: 'p1', before: 'p3' }, block: p('p2', '二') },
  ])
  assert.deepEqual(planReplay([p('p2', '二')], [p('p1', '一'), p('p2', '二')]), [
    { kind: 'insert', at: { parent: undefined, after: undefined, before: 'p2' }, block: p('p1', '一') },
  ])
})

test('两块换位：挪一次就够，排在后面的那块挪到前面那块之前', () => {
  assert.deepEqual(planReplay([p('p1', '一'), p('p2', '二')], [p('p2', '二'), p('p1', '一')]), [
    { kind: 'move', blockId: 'p2', to: { parent: undefined, before: 'p1' } },
  ])
})

test('删、改、插、挪混在一起：按这个先后排，每一步的位置按前面的步骤做完之后的树算', () => {
  const current = [p('p1', 'a'), p('p2', 'b'), p('p3', 'c')]
  const target = [p('p3', 'c'), p('p1', 'A'), p('p4', 'd')]
  assert.deepEqual(planReplay(current, target), [
    { kind: 'delete', blockId: 'p2' },
    { kind: 'update', blockId: 'p1', change: { content: 'A' } },
    { kind: 'insert', at: { parent: undefined, after: 'p1', before: undefined }, block: p('p4', 'd') },
    { kind: 'move', blockId: 'p3', to: { parent: undefined, before: 'p1' } },
  ])
})

test('换了类型却装不下留着的子块：后端会拒，整个计划作废交回 null', () => {
  const current = [list('L', [item('a', '甲')])]
  const target = [p('L', '文字', [item('a', '甲')])]
  assert.equal(planReplay(current, target), null)
})

test('算完必须和目标一模一样', () => {
  const tree = [p('p1', '一'), list('L', [item('a', '甲'), item('b', '乙')])]
  const moved = [list('L', [item('b', '乙'), item('a', '甲')]), p('p1', '一')]
  const steps = planReplay(tree, moved)
  assert.ok(steps)
  assert.deepEqual(steps, [
    // 先挪顶层的，再挪列表里面的
    { kind: 'move', blockId: 'L', to: { parent: undefined, before: 'p1' } },
    { kind: 'move', blockId: 'b', to: { parent: 'L', before: 'a' } },
  ])
})