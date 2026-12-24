/**
 * 待发正文的去向（node --test）：离开文档、跑结构命令、撤销结构变更之前都要先发出去，不能丢。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { DocTreeView } from '@/api/generated/DocTreeView'
import { EditorHarness } from '../../../../test/editorHarness.ts'
import { flushBeforeLeave, flushPendingSaves } from './pendingSaves.ts'
import { UndoStack } from './undo/UndoStack.ts'

const { executeAddBlockAfter, runEditorCommand } = await import('./Commands.ts')
const { applyUndoResult } = await import('./undo/apply.ts')
const { updateBlock } = await import('@/api/knowledge')

function p(id: string, content = ''): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children: [] }
}

function fileTree(id: string, title: string): DocTreeView {
  return { id, type: 'doc', title, props: {}, children: [p(`${id}-p`, '正文')] }
}

test('补发待发正文：逐块取走最新正文交给 save；没有待发的什么都不做', () => {
  const pending = new Map<string, string>([
    ['p1', '新'],
    ['p2', '正文'],
  ])
  const saved: Array<[string, string]> = []
  const pendingSaves = {
    pendingBlockIds: () => [...pending.keys()],
    takePending: (blockId: string) => {
      const content = pending.get(blockId)
      if (content === undefined) return null
      pending.delete(blockId)
      return content
    },
  }
  flushPendingSaves(pendingSaves, (blockId, content) => saved.push([blockId, content]))
  assert.deepEqual(saved, [
    ['p1', '新'],
    ['p2', '正文'],
  ])
  assert.equal(pending.size, 0)
  flushPendingSaves(pendingSaves, () => assert.fail('没有待发正文时不该保存'))
})

test('离开单文件：树在离开这一刻冻住，之后换成下一篇也不串到旧文件', () => {
  const leaving = fileTree('old', '旧的一篇')
  let current = leaving
  const committed: Array<{ label: string; tree: DocTreeView }> = []
  flushBeforeLeave(
    {
      isFile: true,
      pendingBlockIds: () => ['old-p'],
      takePending: () => '正文',
      buildFileTree: () => current,
    },
    {
      commitFile: (label, tree) => committed.push({ label, tree }),
      commitContent: () => assert.fail('单文件不按块写'),
    },
  )
  current = fileTree('new', '下一篇')
  assert.equal(committed.length, 1)
  assert.equal(committed[0]?.label, 'leave')
  assert.equal(committed[0]?.tree, leaving)
  assert.equal(committed[0]?.tree.title, '旧的一篇')
})

test('离开知识库文档：每块待发正文取走时的内容交给队列，不按整树存', () => {
  const pending = new Map<string, string>([
    ['p1', '甲'],
    ['p2', '乙'],
  ])
  const saved: Array<[string, string]> = []
  flushBeforeLeave(
    {
      isFile: false,
      pendingBlockIds: () => [...pending.keys()],
      takePending: (blockId) => {
        const content = pending.get(blockId)
        if (content === undefined) return null
        pending.delete(blockId)
        return content
      },
      buildFileTree: () => assert.fail('知识库文档不存整树'),
    },
    {
      commitFile: () => assert.fail('知识库文档不存整树'),
      commitContent: (blockId, content) => saved.push([blockId, content]),
    },
  )
  assert.deepEqual(saved, [
    ['p1', '甲'],
    ['p2', '乙'],
  ])
})

test('打字→结构命令→撤销：命令前先补发正文，撤销回到结构快照时后端已经有它', () => {
  // 用户刚在 p1 打了「新」：树里已经是新正文，300ms 的保存定时器还没到
  const h = new EditorHarness([p('p1', '新'), p('p2', '乙')], { blockId: 'p1', offset: 1 })
  const pending = new Map<string, string>([['p1', '新']])
  const pendingSaves = {
    pendingBlockIds: () => [...pending.keys()],
    takePending: (blockId: string) => {
      const content = pending.get(blockId)
      if (content === undefined) return null
      pending.delete(blockId)
      return content
    },
  }
  const save = (blockId: string, content: string): void => {
    h.ctx.commit(`content:${blockId}`, (version) =>
      updateBlock('workspace', 'document', blockId, { content }, version),
    )
  }
  const flush = (): void => flushPendingSaves(pendingSaves, save)
  const undoStack = new UndoStack()

  runEditorCommand(
    h.ctx,
    { getTree: () => h.tree, getCursor: () => h.cursor, flushPendingSaves: flush, undoStack },
    (ctx) => executeAddBlockAfter(ctx, 'p1'),
  )
  const inserted = h.tree[1]!
  assert.deepEqual(
    h.commits.map((commit) => commit.label),
    ['content:p1', `insert:${inserted.id}`],
    '结构命令前先发正文，再发命令自己的改动',
  )
  assert.deepEqual(pending, new Map(), '正文已经发出去，不再有待发项')

  const result = undoStack.popUndo()
  assert.equal(result?.type, 'structural')
  if (result?.type !== 'structural') return
  const order: string[] = []
  let restored: BlockNodeView[] | null = null
  applyUndoResult(result, {
    getTree: () => h.tree,
    setTreeSync: (updater) => {
      h.tree = updater(h.tree)
    },
    cancelPendingSave: (blockId) => pending.delete(blockId),
    flushPendingSaves: () => {
      order.push('flush')
      flush()
    },
    saveContent: save,
    restoreTree: (target) => {
      order.push('restore')
      restored = target
    },
  })
  assert.deepEqual(order, ['flush', 'restore'], '撤销换树前先补发，再换树')
  assert.deepEqual(restored, [p('p1', '新'), p('p2', '乙')])
  assert.equal(
    h.commits.some((commit) => commit.label === 'content:p1'),
    true,
    '撤销结构变更不会把打字的正文丢掉',
  )
})