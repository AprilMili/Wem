/**
 * 删除确认对话框的文案：文件/文档写明进回收站，知识库空文件夹写明只删空目录
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { documentDeleteCopy, emptyFolderDeleteCopy, fileDeleteCopy } from './treeDeleteCopy.ts'

test('文件删除确认：点名文件，写清进系统回收站、可还原', () => {
  const copy = fileDeleteCopy('report.md', false)
  assert.equal(copy.title, '删除文件「report.md」？')
  assert.match(copy.description, /移进系统回收站/)
  assert.match(copy.description, /还原/)
  assert.equal(copy.confirmLabel, '移进回收站')
})

test('文件夹删除确认：点名文件夹，写清里面的内容一起进回收站', () => {
  const copy = fileDeleteCopy('src', true)
  assert.equal(copy.title, '删除文件夹「src」？')
  assert.match(copy.description, /里面的内容/)
  assert.match(copy.description, /系统回收站/)
})

test('文档删除确认：写清文档文件进回收站', () => {
  const copy = documentDeleteCopy('周会记录')
  assert.equal(copy.title, '删除文档「周会记录」？')
  assert.match(copy.description, /系统回收站/)
})

test('知识库空文件夹删除确认：照 folders.delete 的后端规则，只删空文件夹', () => {
  const copy = emptyFolderDeleteCopy('空夹')
  assert.equal(copy.title, '删除文件夹「空夹」？')
  assert.match(copy.description, /只删除空文件夹/)
  assert.doesNotMatch(copy.description, /回收站/)
})