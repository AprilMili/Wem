/**
 * 文件树隐藏规则（node --test 跑，纯路径判断）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { visibleFileEntries } from './fileTreeFilter.ts'

const NESTED = 'L:\\proj\\docs\\WemNotes'

function entry(path: string) {
  const name = path.split('\\').pop() ?? path
  return { path, name }
}

test('知识库根文件夹从文件树里隐藏，普通文件夹保留', () => {
  const entries = [
    entry('L:\\proj\\README.md'),
    entry('L:\\proj\\WemNotes'),
    entry('L:\\proj\\docs'),
    entry('L:\\proj\\other'),
  ]
  assert.deepEqual(
    visibleFileEntries(entries, ['L:\\proj\\WemNotes']).map((item) => item.name),
    ['README.md', 'docs', 'other'],
  )
})

test('嵌套的知识库根也藏掉；知识库根里面的内容（资源、笔记）也不在文件树出现', () => {
  const entries = [entry('L:\\proj\\docs\\WemNotes'), entry('L:\\proj\\docs\\readme.md')]
  assert.deepEqual(
    visibleFileEntries(entries, [NESTED]).map((item) => item.name),
    ['readme.md'],
  )
  const inside = [entry('L:\\proj\\docs\\WemNotes\\a.wemd'), entry('L:\\proj\\docs\\WemNotes\\img')]
  assert.deepEqual(visibleFileEntries(inside, [NESTED]), [])
})

test('前缀相同的兄弟文件夹不算命中；大小写与分隔符不同仍认得是同一个路径', () => {
  const entries = [entry('L:\\proj\\WemNotes2'), entry('L:\\proj\\WEMNOTES\\x.wemd')]
  assert.deepEqual(
    visibleFileEntries(entries, ['l:/PROJ/wemnotes']).map((item) => item.name),
    ['WemNotes2'],
  )
})

test('没有知识库根时原样返回全部条目', () => {
  const entries = [entry('L:\\proj\\a.txt'), entry('L:\\proj\\b')]
  assert.deepEqual(visibleFileEntries(entries, []), entries)
})