/**
 * 按扩展名分派的规则（node --test 跑，纯函数）
 *
 * 「点开文件该看什么」只有这里一处：笔记进编辑器，其余不管认不认识都进代码预览
 * （语言只决定有没有高亮）。写错一格的后果是用户点了文件跳出应用，所以钉成用例。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileKind } from './fileKind.ts'

test('.wemd 是笔记：进编辑器', () => {
  assert.equal(fileKind('/w/笔记/设计.wemd'), 'note')
  assert.equal(fileKind('C:\\w\\笔记\\设计.WEMD'), 'note')
})

test('常见源码扩展名进代码预览', () => {
  for (const path of ['a.ts', 'a.tsx', 'b.js', 'c.py', 'd.rs', 'e.md', 'f.json', 'g.yaml', 'h.sql']) {
    assert.equal(fileKind(path), 'code', path)
  }
})

test('无扩展名的文件名也算代码', () => {
  assert.equal(fileKind('/repo/Makefile'), 'code')
  assert.equal(fileKind('/repo/Dockerfile'), 'code')
})

test('其余的也进代码预览：点了文件不跳出应用，二进制/超大由预览判', () => {
  for (const path of ['a.pdf', 'a.docx', 'a.png', 'a.zip', 'a.exe', 'notes', 'a.unknownext']) {
    assert.equal(fileKind(path), 'code', path)
  }
})

