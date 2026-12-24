/**
 * editorHarness 自己的测试（node --test）：排进队列的 send 要等到读 commits 时才跑。
 * 真实的编辑器把 send 留到前一步交回版本号之后才执行，闭包里晚绑定的值到那时才定；
 * 替身要是当场就发，这类 bug（排进队列之后才改的锚点、循环变量）就进不了网。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import { EditorHarness, type SentStep } from './editorHarness.ts'

const EMPTY_SNAPSHOT = {} as DocumentSnapshot

test('commit 的 send 留到读 commits 时才跑：排进队列之后才改的值，发出去的是改过的那个', () => {
  const h = new EditorHarness([])
  let anchor = 'a'
  h.ctx.commit('move:x', () => {
    h.record('moveBlock', ['x', { parent: undefined, after: anchor }])
    return Promise.resolve(EMPTY_SNAPSHOT)
  })
  anchor = 'b'
  const expected: SentStep = { method: 'moveBlock', blockId: 'x', to: { parent: undefined, after: 'b' } }
  assert.deepEqual(h.commits, [{ label: 'move:x', step: expected }], 'send 跑的时候 anchor 已经是 b')
})

test('按调用的先后排队：commit、待发的正文、再 commit，发出去还是这个顺序；读过之后队列清空', () => {
  const h = new EditorHarness([{ id: 'p', type: 'paragraph', content: '改过了', props: {}, children: [] }], null, ['p'])
  h.ctx.commit('first', () => {
    h.record('deleteBlock', ['first'])
    return Promise.resolve(EMPTY_SNAPSHOT)
  })
  h.ctx.flushPendingSave('p')
  h.ctx.commit('second', () => {
    h.record('deleteBlock', ['second'])
    return Promise.resolve(EMPTY_SNAPSHOT)
  })
  const step = (blockId: string): SentStep => ({ method: 'deleteBlock', blockId })
  assert.deepEqual(h.commits, [
    { label: 'first', step: step('first') },
    { label: 'content:p', step: { method: 'updateBlock', blockId: 'p', change: { content: '改过了' } } },
    { label: 'second', step: step('second') },
  ])
  h.commits.length = 0
  assert.deepEqual(h.commits, [], '读过一次之后不再重发')
})