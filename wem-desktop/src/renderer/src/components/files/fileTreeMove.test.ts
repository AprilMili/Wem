/**
 * 文件树拖动移动的纯规则：同目录、自身、子孙都拒绝
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { relativeDisplayPath, resolveFileMove } from './fileTreeMove.ts'

const ROOT = 'L:\\proj'

test('把文件拖到别的文件夹：目标路径是目标文件夹下的同名路径', () => {
  assert.deepEqual(resolveFileMove('L:\\proj\\a.md', 'L:\\proj\\docs'), {
    ok: true,
    targetPath: 'L:\\proj\\docs\\a.md',
  })
})

test('同目录、拖到自己、拖进自己的子目录都拒绝', () => {
  assert.equal(resolveFileMove('L:\\proj\\docs\\a.md', 'L:\\proj\\docs').ok, false)
  assert.equal(resolveFileMove('L:\\proj\\docs', 'L:\\proj\\docs').ok, false)
  assert.equal(resolveFileMove('L:\\proj\\docs', 'L:\\proj\\docs\\deep').ok, false)
})

test('相对路径按工作台分隔符拼，基准自己就是点', () => {
  assert.equal(relativeDisplayPath(ROOT, 'L:\\proj\\src\\a.ts'), 'src\\a.ts')
  assert.equal(relativeDisplayPath(ROOT, ROOT), '.')
})