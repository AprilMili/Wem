/**
 * 上下文模型的两个纯函数（node --test 跑）
 *
 * 键要能把个人空间、空工作台、每个文件夹的工作台区分开——布局文档按它分份存，撞了就串标签。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { contextKeyOf, folderOfContext } from './contextModel.ts'

test('contextKeyOf：个人空间、没选文件夹的工作台、每个文件夹的工作台各有一把键，互不相同', () => {
  const keys = [
    contextKeyOf({ kind: 'personal' }),
    contextKeyOf({ kind: 'workbench' }),
    contextKeyOf({ kind: 'workbench', folder: 'L:\\CCSpace\\Wem' }),
    contextKeyOf({ kind: 'workbench', folder: 'L:\\CCSpace\\Note' }),
  ]
  assert.equal(new Set(keys).size, keys.length)
  assert.equal(contextKeyOf({ kind: 'workbench', folder: 'L:\\CCSpace\\Wem' }), 'workbench:L:\\CCSpace\\Wem')
})

test('folderOfContext：个人空间给它的数据路径，工作台给打开的文件夹，没有就是 null', () => {
  assert.equal(folderOfContext({ kind: 'personal' }, 'C:\\Users\\u\\.wem\\space'), 'C:\\Users\\u\\.wem\\space')
  assert.equal(folderOfContext({ kind: 'personal' }, ''), null)
  assert.equal(folderOfContext({ kind: 'workbench', folder: 'L:\\CCSpace\\Wem' }, 'C:\\Users\\u\\.wem\\space'), 'L:\\CCSpace\\Wem')
  assert.equal(folderOfContext({ kind: 'workbench' }, 'C:\\Users\\u\\.wem\\space'), null)
})