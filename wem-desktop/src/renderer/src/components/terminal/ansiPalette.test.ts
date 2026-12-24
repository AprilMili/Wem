/**
 * 终端 ANSI 16 色（node --test 跑）：亮暗两套都得是完整的十六色，且颜色互不重复
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { ANSI_PALETTE } from './ansiPalette.ts'

const NAMES = [
  'black',
  'red',
  'green',
  'yellow',
  'blue',
  'magenta',
  'cyan',
  'white',
  'brightBlack',
  'brightRed',
  'brightGreen',
  'brightYellow',
  'brightBlue',
  'brightMagenta',
  'brightCyan',
  'brightWhite',
]

test('亮暗两套各十六色：#rrggbb，互不重复', () => {
  for (const mode of ['light', 'dark'] as const) {
    const palette = ANSI_PALETTE[mode]
    assert.deepEqual(Object.keys(palette).sort(), [...NAMES].sort(), `${mode} 的色名`)
    for (const name of NAMES) {
      assert.match(palette[name as keyof typeof palette], /^#[0-9a-f]{6}$/, `${mode}.${name}`)
    }
    assert.equal(new Set(Object.values(palette)).size, 16, `${mode} 的十六色不该重复`)
  }
})