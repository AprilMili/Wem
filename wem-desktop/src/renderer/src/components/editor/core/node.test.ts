/**
 * 块的构造、属性读取、父子规则和找路（node --test 跑，不碰 DOM）。
 * 父子规则读的是生成的规则表 api/generated/blockRules.ts，和后端 rules.rs 同一张表。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import {
  canAccept,
  canHold,
  cloneSubtree,
  codeLanguage,
  headingLevel,
  indexTree,
  isWithin,
  listOrdered,
  makeNode,
  newBlockId,
  textOf,
} from './node.ts'

function item(id: string, content: string, children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'list_item', content, props: {}, children }
}

function list(id: string, children: BlockNodeView[]): BlockNodeView {
  return { id, type: 'list', props: { ordered: false }, children }
}

function withProps(type: string, props: Record<string, unknown>): BlockNodeView {
  return { id: 'x', type, props, children: [] }
}

test('块的 ID：创建时间（世界时，精确到秒）、横线、七个随机字符', () => {
  assert.match(newBlockId(new Date(Date.UTC(2024, 0, 2, 3, 4, 5))), /^20240102030405-[0-9a-z]{7}$/)
  assert.notEqual(newBlockId(), newBlockId(), '两次生成的随机部分不同')
})

test('makeNode 不写没有的键：没给正文和引用，这两个键就不出现', () => {
  assert.deepEqual(Object.keys(makeNode('paragraph')).sort(), ['children', 'id', 'props', 'type'])
  const full = makeNode('image', { ref: 'asset-1', props: { caption: '图' } })
  assert.deepEqual({ ...full, id: 'x' }, { id: 'x', type: 'image', props: { caption: '图' }, children: [], ref: 'asset-1' })
})

test('cloneSubtree 每一块都换新 ID，正文和属性照抄，原来的树不动', () => {
  const source = list('L', [item('a', '甲')])
  const copy = cloneSubtree(source)
  assert.notEqual(copy.id, 'L')
  assert.notEqual(copy.children[0].id, 'a')
  assert.deepEqual({ ...copy, id: 'L', children: [{ ...copy.children[0], id: 'a' }] }, source)
  assert.deepEqual(source, list('L', [item('a', '甲')]))
})

test('属性的默认值：标题级别不是 1 到 6 的数就按一级，列表没写按无序，代码块没写语言按纯文本', () => {
  assert.deepEqual([1, 6, 2].map((level) => headingLevel(withProps('heading', { level }))), [1, 6, 2])
  for (const level of [undefined, 0, 7, -1, '2']) assert.equal(headingLevel(withProps('heading', { level })), 1, String(level))
  assert.equal(headingLevel(withProps('heading', {})), 1)
  assert.equal(listOrdered(withProps('list', { ordered: true })), true)
  assert.equal(listOrdered(withProps('list', { ordered: 'yes' })), false)
  assert.equal(codeLanguage(withProps('code_block', { language: 'rust' })), 'rust')
  assert.equal(codeLanguage(withProps('code_block', { language: '' })), 'plaintext')
  assert.equal(codeLanguage(withProps('code_block', {})), 'plaintext')
})

test('父子规则跟着生成的规则表：文档根装任意块，标题什么都不装，列表只装列表项，列表项装任意块', () => {
  assert.equal(canHold(null, 'paragraph'), true)
  assert.equal(canHold(null, 'list'), true)
  assert.equal(canHold(withProps('heading', { level: 1 }), 'paragraph'), false)
  assert.equal(canHold(list('L', []), 'paragraph'), false)
  assert.equal(canHold(list('L', []), 'list_item'), true)
  assert.equal(canHold(item('a', ''), 'list'), true)
  assert.equal(canHold(item('a', ''), 'paragraph'), true)
  assert.equal(canHold(withProps('blockquote', {}), 'paragraph'), true)
  assert.equal(canHold(withProps('no_such_type', {}), 'paragraph'), false, '规则表里没有的类型不装')
})

test('canAccept：先看父块装不装这种类型；列表项只能待在列表里，拖到根下、拖进提示块都不接', () => {
  const paragraph = withProps('paragraph', {})
  const listItem = item('a', '甲')
  const subList = list('sub', [])
  assert.equal(canAccept(null, paragraph), true)
  assert.equal(canAccept(list('L', []), paragraph), false, '段落进不了列表')
  assert.equal(canAccept(list('L', []), listItem), true)
  assert.equal(canAccept(null, listItem), false, '列表项拖到根下是孤儿')
  assert.equal(canAccept(withProps('callout', {}), listItem), false, '提示块装得下任意块，也不收留孤儿列表项')
  assert.equal(canAccept(withProps('callout', {}), subList), true, '整个列表拖进提示块可以')
  assert.equal(canAccept(paragraph, subList), false, '段落不装子块')
})

test('indexTree 找块和父块；isWithin 回答「这个 ID 是不是在这棵子树里」；textOf 取第一段有文字的正文', () => {
  const tree = [list('L', [item('a', '', [list('sub', [item('x', '子')])])])]
  const index = indexTree(tree)
  assert.equal(index.node('x'), tree[0].children[0].children[0].children[0])
  assert.equal(index.parent('x')?.id, 'sub')
  assert.equal(index.node('nope'), null)
  assert.equal(index.parent('L'), null)
  assert.equal(isWithin('x', tree[0]), true, 'x 在 L 的子树里')
  assert.equal(isWithin('L', tree[0]), true, '子树的根算在里面')
  assert.equal(isWithin('L', tree[0].children[0]), false, '父块不在子块的子树里')
  assert.equal(isWithin('nope', tree[0]), false)
  assert.equal(textOf(tree[0]), '子')
  assert.equal(textOf(item('p', '')), '')
})