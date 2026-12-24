/**
 * 按扩展名分派的规则（node --test 跑，纯函数）
 *
 * 「点开文件该看什么」只有这里一处：笔记进编辑器，Chromium 能解的图片与 PDF 进查看器，
 * 其余文本进代码预览（语言只决定有没有高亮）。打不开的二进制按扩展名在打开之前就拦下：
 * 不开标签，也不交给别的程序。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileKind, isBinaryPath } from './fileKind.ts'

test('.wemd 是笔记：进编辑器', () => {
  assert.equal(fileKind('/w/笔记/设计.wemd'), 'note')
  assert.equal(fileKind('C:\\w\\笔记\\设计.WEMD'), 'note')
})

test('常见源码扩展名进代码预览', () => {
  for (const path of ['a.ts', 'a.tsx', 'b.js', 'c.py', 'd.rs', 'e.md', 'f.json', 'g.yaml', 'h.sql']) {
    assert.equal(fileKind(path), 'code', path)
  }
})

test('Chromium 能解的图片进图片查看器：不分大小写', () => {
  for (const path of ['a.png', 'a.JPG', 'a.jpeg', 'a.gif', 'a.webp', 'a.svg', 'a.bmp', 'a.avif', 'a.ico']) {
    assert.equal(fileKind(path), 'image', path)
  }
})

test('PDF 单独一类', () => {
  assert.equal(fileKind('a.pdf'), 'pdf')
  assert.equal(fileKind('C:\\w\\论文.PDF'), 'pdf')
})

test('无扩展名的文件名也算代码', () => {
  assert.equal(fileKind('/repo/Makefile'), 'code')
  assert.equal(fileKind('/repo/Dockerfile'), 'code')
})

test('名单外的也进代码预览：点了文件不跳出应用', () => {
  for (const path of ['notes', 'a.unknownext', 'a.toml']) {
    assert.equal(fileKind(path), 'code', path)
  }
})

test('二进制按扩展名认，不分大小写；能查看的图片、PDF 与名单外的（含没扩展名的）一律当文本', () => {
  for (const path of ['a.tiff', 'a.HEIC', 'a.psd', 'a.icns', 'a.docx', 'a.zip', 'a.exe', 'a.ttf', 'a.sqlite', 'a.mp4']) {
    assert.equal(isBinaryPath(path), true, path)
  }
  for (const path of ['a.ts', 'a.rs', 'a.md', 'a.svg', 'a.png', 'a.JPG', 'a.pdf', 'a.unknownext', 'Makefile', '.gitignore']) {
    assert.equal(isBinaryPath(path), false, path)
  }
})
