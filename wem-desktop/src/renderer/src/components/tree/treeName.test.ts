/**
 * 文件名截断拆分：词干与扩展名分开，扩展名不会被截掉
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { splitDisplayName } from './treeName.ts'

test('保留最后一个扩展名（含点）；没有扩展名与点开头的文件整段都是词干', () => {
  assert.deepEqual(splitDisplayName('report.md'), { stem: 'report', extension: '.md' })
  assert.deepEqual(splitDisplayName('archive.tar.gz'), { stem: 'archive.tar', extension: '.gz' })
  assert.deepEqual(splitDisplayName('Makefile'), { stem: 'Makefile', extension: '' })
  assert.deepEqual(splitDisplayName('.gitignore'), { stem: '.gitignore', extension: '' })
})