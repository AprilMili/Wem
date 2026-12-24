/**
 * Markdown 表格源码的读和写（node --test 跑，不碰 DOM）。
 * 表格块把整张表存在正文里，这里是这份源码唯一的读法。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { DEFAULT_TABLE, isTableDelimiter, parseAlignment, parseCells, serializeCells } from './tableMarkdown.ts'

test('分隔行：两头是竖线，每格只有短横、冒号和空格，短横至少一个', () => {
  for (const line of ['|---|', '| --- | --- |', '| :-: | --: |', '|-|', '  | :-- |  ']) assert.ok(isTableDelimiter(line), line)
  for (const line of ['---', '| a |', '| |', '|::|', '||', '', '|--|--| |']) assert.equal(isTableDelimiter(line), false, line)
})

test('读单元格：第二行是分隔行就跳过，两头竖线可有可无，<br> 变换行；空表给一行一列空格子', () => {
  assert.deepEqual(parseCells('| a | b |\n| --- | --- |\n| 1 | 2 |'), [['a', 'b'], ['1', '2']])
  assert.deepEqual(parseCells('a | b\n1 | 2'), [['a', 'b'], ['1', '2']])
  assert.deepEqual(parseCells('| x<br>y |'), [['x\ny']])
  assert.deepEqual(parseCells('|---|---|\n| a |'), [['---', '---'], ['a']], '分隔行不在第二行就当数据')
  assert.deepEqual(parseCells(''), [['']])
  assert.deepEqual(parseCells('|  |'), [['']])
})

test('读对齐：第二行是分隔行才读，冒号在哪边就往哪边对齐，没有冒号留空', () => {
  assert.deepEqual(parseAlignment('| a | b | c | d |\n| :-- | :-: | --: | --- |\n| 1 | 2 | 3 | 4 |'), ['left', 'center', 'right', ''])
  assert.deepEqual(parseAlignment('| a |\n| 1 |'), [])
  assert.deepEqual(parseAlignment('| a |'), [])
})

test('写回规范形式：每列至少 5 个字宽，按最长的格子对齐，换行写成 <br>，对齐写进分隔行', () => {
  assert.equal(serializeCells([['a', 'b'], ['1', '2']], []), '| a   | b   |\n| --- | --- |\n| 1   | 2   |')
  assert.equal(
    serializeCells(
      [
        ['名称', '备注'],
        ['一个很长的名字', 'x\ny'],
      ],
      ['left', 'right'],
    ),
    '| 名称      | 备注     |\n| :------- | ------: |\n| 一个很长的名字 | x<br>y |',
  )
  assert.equal(serializeCells([], []), '')
  assert.deepEqual(parseCells(DEFAULT_TABLE), [['列 1', '列 2'], ['', '']])
})