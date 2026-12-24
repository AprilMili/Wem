/**
 * 文档树的数据整形（node --test 跑，纯函数）：文档 + 文件夹清单合出树，空文件夹也留下；
 * 只有既没有文档也没有子文件夹的叶子才能删。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { DocumentSummary } from '@/api/generated/DocumentSummary.ts'
import { buildKnowledgeTree, folderDeleteBlockReason, folderIsEmpty } from './knowledgeTree.ts'

function doc(id: string, folder: string): DocumentSummary {
  return {
    doc_id: id,
    title: id,
    folder,
    path: folder === '' ? `${id}.wemd` : `${folder}/${id}.wemd`,
  }
}

test('文档与文件夹清单合出树：根文档、嵌套文档、空文件夹都在，祖先目录自动补齐', () => {
  const tree = buildKnowledgeTree(
    [doc('根', ''), doc('资料里', '资料'), doc('读书笔记', '资料/读书')],
    ['空', '资料', '资料/读书', '资料/读书/更深'],
  )
  assert.deepEqual(
    tree.rootDocs.map((item) => item.doc_id),
    ['根'],
  )
  assert.deepEqual(
    tree.folders.map((node) => node.path),
    ['空', '资料'],
  )
  assert.deepEqual(
    tree.folders[0],
    { path: '空', name: '空', docs: [], children: [] },
  )
  const data = tree.folders[1]
  assert.deepEqual(data?.docs.map((item) => item.doc_id), ['资料里'])
  assert.deepEqual(data?.children.map((node) => node.path), ['资料/读书'])
  assert.deepEqual(data?.children[0]?.docs.map((item) => item.doc_id), ['读书笔记'])
  assert.deepEqual(data?.children[0]?.children.map((node) => node.path), ['资料/读书/更深'])
})

test('空文件夹只有没有文档、也没有子文件夹时才删得掉；理由说清为什么灰着', () => {
  const tree = buildKnowledgeTree([doc('文档', '有文档')], ['空', '有子', '有子/里面', '有文档'])
  const empty = tree.folders.find((node) => node.path === '空')
  const parent = tree.folders.find((node) => node.path === '有子')
  const withDoc = tree.folders.find((node) => node.path === '有文档')
  assert.ok(empty !== undefined && parent !== undefined && withDoc !== undefined)
  assert.equal(folderIsEmpty(empty), true)
  assert.equal(folderDeleteBlockReason(empty), null)
  assert.equal(folderIsEmpty(parent), false)
  assert.match(folderDeleteBlockReason(parent) ?? '', /只能删空文件夹/)
  assert.equal(folderIsEmpty(withDoc), false)
  assert.match(folderDeleteBlockReason(withDoc) ?? '', /只能删空文件夹/)
})

test('路径写法不齐（反斜杠、首尾斜杠）也归到同一个文件夹；没有文档与文件夹时是空树', () => {
  const tree = buildKnowledgeTree([doc('一篇', '/资料/读书/')], ['资料\\读书'])
  assert.deepEqual(tree.folders.map((node) => node.path), ['资料'])
  assert.deepEqual(tree.folders[0]?.children.map((node) => node.path), ['资料/读书'])
  assert.deepEqual(tree.folders[0]?.children[0]?.docs.map((item) => item.doc_id), ['一篇'])
  assert.deepEqual(buildKnowledgeTree([], []), { rootDocs: [], folders: [], folderPaths: [] })
})
