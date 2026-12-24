/**
 * 文件扩展名到 lucide 图标的映射表
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileJson,
  FileTerminal,
  FileText,
  Folder,
  FolderOpen,
} from 'lucide-react'
import { fileIconFor, folderIcon } from './fileIcon.ts'

test('按扩展名映射到对应图标，大小写不敏感', () => {
  assert.equal(fileIconFor('src/main.rs'), FileCode)
  assert.equal(fileIconFor('App.TSX'), FileCode)
  assert.equal(fileIconFor('README.md'), FileText)
  assert.equal(fileIconFor('config.yml'), FileText)
  assert.equal(fileIconFor('package.json'), FileJson)
  assert.equal(fileIconFor('logo.png'), FileImage)
  assert.equal(fileIconFor('bundle.tar.gz'), FileArchive)
  assert.equal(fileIconFor('deploy.sh'), FileTerminal)
})

test('.wemd 用与标签一致的笔记图标（FileText）；认不出的扩展名落到 File', () => {
  assert.equal(fileIconFor('知识库/周会.wemd'), FileText)
  assert.equal(fileIconFor('mystery.xyz'), File)
  assert.equal(fileIconFor('LICENSE'), File)
  assert.equal(fileIconFor('.gitignore'), File)
})

test('文件夹图标分开启与合上两态', () => {
  assert.equal(folderIcon(true), FolderOpen)
  assert.equal(folderIcon(false), Folder)
})