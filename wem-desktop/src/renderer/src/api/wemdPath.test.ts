/**
 * 标题 → wemd 文件名的规则（node --test 跑，纯函数）
 *
 * 它是「点磁盘上的 .wemd 打开那一篇文档」的唯一线索，规则与 daemon 的 naming.rs
 * 一一对应：这几个用例就是两边对得上的凭证。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { wemdFileName, wemdFileStem } from './wemdPath.ts'

test('普通标题原样做文件名', () => {
  assert.equal(wemdFileName('设计笔记'), '设计笔记.wemd')
  assert.equal(wemdFileName('v1.2 计划'), 'v1.2 计划.wemd')
})

test('禁用字符与控制字符换成下划线', () => {
  assert.equal(wemdFileStem('a<b>c:d"e|f?g*h'), 'a_b_c_d_e_f_g_h')
  assert.equal(wemdFileStem('a/b\\c'), 'a_b_c')
  assert.equal(wemdFileStem('tab\there'), 'tab_here')
})

test('首尾的点与空格去掉（Windows 不认）', () => {
  assert.equal(wemdFileStem('  ..标题..  '), '标题')
})

test('整个标题都不可用时叫「未命名」', () => {
  assert.equal(wemdFileName(''), '未命名.wemd')
  // 全是下划线也算「没名字」：三个禁用字符换完只剩下划线
  assert.equal(wemdFileName('***'), '未命名.wemd')
})

test('Windows 设备名后面加下划线', () => {
  assert.equal(wemdFileName('NUL'), 'NUL_.wemd')
  assert.equal(wemdFileName('NUL.txt'), 'NUL_.txt.wemd')
  assert.equal(wemdFileName('com1'), 'com1_.wemd')
})

test('超长标题截到 120 个字符', () => {
  const stem = wemdFileStem('长'.repeat(200))
  assert.equal([...stem].length, 120)
})