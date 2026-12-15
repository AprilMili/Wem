/**
 * 按扩展名分派的规则（node --test 跑，纯函数）
 *
 * 这张表是「点开文件该看什么」的唯一出处：笔记进编辑器，其余不管认不认识都进代码预览
 * （语言包只决定有没有高亮）。写错一格的后果是用户点了文件跳出应用，所以钉成用例。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileBaseName, fileExtension, fileKind, languageFromPath } from './fileKind.ts'

test('.wemd 是笔记：进编辑器', () => {
  assert.equal(fileKind('/w/笔记/设计.wemd'), 'note')
  assert.equal(fileKind('C:\\w\\笔记\\设计.WEMD'), 'note')
})

test('语言包覆盖的扩展名进代码预览，语言标识落在语言包认的那几个名字上', () => {
  for (const path of ['a.ts', 'a.tsx', 'b.js', 'c.py', 'd.rs', 'e.md', 'f.json', 'g.yaml', 'h.sql']) {
    assert.equal(fileKind(path), 'code', path)
  }
  assert.equal(languageFromPath('x.rs'), 'rust')
  assert.equal(languageFromPath('x.tsx'), 'typescript')
  assert.equal(languageFromPath('x.jsx'), 'javascript')
  assert.equal(languageFromPath('x.yml'), 'yaml')
})

test('无扩展名但认识的文件名也算代码，按它的语言高亮', () => {
  assert.equal(fileKind('/repo/Makefile'), 'code')
  assert.equal(fileKind('/repo/Dockerfile'), 'code')
  assert.equal(languageFromPath('/repo/Makefile'), 'makefile')
})

test('其余的也进代码预览、按纯文本显示：点了文件不跳出应用，二进制/超大由预览判', () => {
  for (const path of ['a.pdf', 'a.docx', 'a.png', 'a.zip', 'a.exe', 'notes', 'a.unknownext']) {
    assert.equal(fileKind(path), 'code', path)
    assert.equal(languageFromPath(path), 'plaintext', path)
  }
})

test('文件名与扩展名解析兼容两种分隔符', () => {
  assert.equal(fileBaseName('/a/b/c.ts'), 'c.ts')
  assert.equal(fileBaseName('C:\\a\\b\\c.ts'), 'c.ts')
  assert.equal(fileExtension('/a/.gitignore'), '')
  assert.equal(fileExtension('/a/b.TS'), 'ts')
})