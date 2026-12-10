/**
 * 按扩展名分派的规则（node --test 跑，纯函数）
 *
 * 这张表是「点开文件该看什么」的唯一出处：笔记进编辑器、语言包覆盖的进代码预览、
 * 其余交系统。写错一格的后果是用户点了没反应或打开错东西，所以钉成用例。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileBaseName, fileExtension, fileKind, languageFromPath } from './fileKind.ts'

test('.wemd 是笔记：进编辑器', () => {
  assert.equal(fileKind('/w/笔记/设计.wemd'), 'note')
  assert.equal(fileKind('C:\\w\\笔记\\设计.WEMD'), 'note')
})

test('语言包覆盖的扩展名进代码预览', () => {
  for (const path of ['a.ts', 'a.tsx', 'b.js', 'c.py', 'd.rs', 'e.md', 'f.json', 'g.yaml', 'h.sql']) {
    assert.equal(fileKind(path), 'code', path)
  }
})

test('无扩展名但认识的文件名也算代码', () => {
  assert.equal(fileKind('/repo/Makefile'), 'code')
  assert.equal(fileKind('/repo/Dockerfile'), 'code')
})

test('其余一律交给系统默认应用（预览器插件以后插在这之前）', () => {
  for (const path of ['a.pdf', 'a.docx', 'a.png', 'a.zip', 'a.exe', 'notes', 'a.unknownext']) {
    assert.equal(fileKind(path), 'external', path)
  }
})

test('语言标识落在 CodeMirror 语言包认的那几个名字上', () => {
  assert.equal(languageFromPath('x.rs'), 'rust')
  assert.equal(languageFromPath('x.tsx'), 'typescript')
  assert.equal(languageFromPath('x.jsx'), 'javascript')
  assert.equal(languageFromPath('x.yml'), 'yaml')
  assert.equal(languageFromPath('x.unknown'), 'plaintext')
})

test('文件名与扩展名解析兼容两种分隔符', () => {
  assert.equal(fileBaseName('/a/b/c.ts'), 'c.ts')
  assert.equal(fileBaseName('C:\\a\\b\\c.ts'), 'c.ts')
  assert.equal(fileExtension('/a/.gitignore'), '')
  assert.equal(fileExtension('/a/b.TS'), 'ts')
})