/**
 * 树的键盘规则与 roving tabindex
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { resolveTabStopId, treeKeyboardAction, type TreeNavRow } from './treeKeyboard.ts'

const ROWS: TreeNavRow[] = [
  { id: 'src', parentId: null, name: 'src', isFolder: true, expanded: true },
  { id: 'src/a.ts', parentId: 'src', name: 'a.ts', isFolder: false, expanded: false },
  { id: 'src/lib', parentId: 'src', name: 'lib', isFolder: true, expanded: false },
  { id: 'docs', parentId: null, name: 'docs', isFolder: true, expanded: false },
  { id: 'README.md', parentId: null, name: 'README.md', isFolder: false, expanded: false },
]

test('roving tabindex：选中项还在就用它，不在或为空时落到第一行', () => {
  assert.equal(resolveTabStopId(ROWS, 'docs'), 'docs')
  assert.equal(resolveTabStopId(ROWS, 'gone'), 'src')
  assert.equal(resolveTabStopId(ROWS, null), 'src')
  assert.equal(resolveTabStopId([], 'src'), null)
})

test('↑↓ 与 Home/End 在可见行之间移动', () => {
  assert.deepEqual(treeKeyboardAction(ROWS, 'src', 'ArrowDown'), { type: 'select', id: 'src/a.ts' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'docs', 'ArrowDown'), { type: 'select', id: 'README.md' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'docs', 'ArrowUp'), { type: 'select', id: 'src/lib' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src', 'End'), { type: 'select', id: 'README.md' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'README.md', 'Home'), { type: 'select', id: 'src' })
  assert.equal(treeKeyboardAction(ROWS, 'README.md', 'ArrowDown'), null)
  assert.equal(treeKeyboardAction(ROWS, 'src', 'ArrowUp'), null)
})

test('→ 展开合着的文件夹；已展开则进第一个子项；文件上没有动作', () => {
  assert.deepEqual(treeKeyboardAction(ROWS, 'docs', 'ArrowRight'), {
    type: 'toggle',
    id: 'docs',
    expand: true,
  })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src', 'ArrowRight'), { type: 'select', id: 'src/a.ts' })
  assert.equal(treeKeyboardAction(ROWS, 'README.md', 'ArrowRight'), null)
})

test('← 折叠展开着的文件夹；已折叠或文件则回到父级', () => {
  assert.deepEqual(treeKeyboardAction(ROWS, 'src', 'ArrowLeft'), {
    type: 'toggle',
    id: 'src',
    expand: false,
  })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src/lib', 'ArrowLeft'), { type: 'select', id: 'src' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src/a.ts', 'ArrowLeft'), { type: 'select', id: 'src' })
  assert.equal(treeKeyboardAction(ROWS, 'docs', 'ArrowLeft'), null)
  assert.equal(treeKeyboardAction(ROWS, 'README.md', 'ArrowLeft'), null)
})

test('Enter 切换/打开，F2 改名，Delete 删除', () => {
  assert.deepEqual(treeKeyboardAction(ROWS, 'docs', 'Enter'), { type: 'toggle', id: 'docs' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src/a.ts', 'Enter'), { type: 'toggle', id: 'src/a.ts' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'src/a.ts', 'F2'), { type: 'rename', id: 'src/a.ts' })
  assert.deepEqual(treeKeyboardAction(ROWS, 'docs', 'Delete'), { type: 'delete', id: 'docs' })
  assert.equal(treeKeyboardAction(ROWS, 'src', 'x'), null)
})