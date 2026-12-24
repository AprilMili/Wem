/**
 * 快捷键匹配（node --test 跑）：键和修饰键都要对上，没登记的谁都不匹配。
 * 导入不带扩展名，加载前先挂 src/renderer/test/editorHarness.ts 的模块钩子。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
// 只为挂模块钩子
import '../../../../../test/editorHarness.ts'

const { matchEvent } = await import('./registry.ts')

function key(key: string, modifiers: Partial<{ ctrl: boolean; meta: boolean; shift: boolean; alt: boolean }> = {}): Parameters<typeof matchEvent>[0] {
  return {
    key,
    ctrlKey: modifiers.ctrl === true,
    metaKey: modifiers.meta === true,
    shiftKey: modifiers.shift === true,
    altKey: modifiers.alt === true,
  }
}

test('带 mod 的快捷键 Ctrl 或 Cmd 都算，Shift 不能多按；键名不分大小写', () => {
  assert.equal(matchEvent(key('b', { ctrl: true }), 'inline.bold'), true)
  assert.equal(matchEvent(key('b', { meta: true }), 'inline.bold'), true)
  assert.equal(matchEvent(key('B', { ctrl: true }), 'inline.bold'), true)
  assert.equal(matchEvent(key('b'), 'inline.bold'), false)
  assert.equal(matchEvent(key('b', { ctrl: true, shift: true }), 'inline.bold'), false)
  assert.equal(matchEvent(key('b', { ctrl: true, alt: true }), 'inline.bold'), false)
  assert.equal(matchEvent(key('h', { ctrl: true, shift: true }), 'inline.highlight'), true)
  assert.equal(matchEvent(key('h', { ctrl: true }), 'inline.highlight'), false)
})

test('不带 mod 的快捷键按了 Ctrl 就不匹配；Shift+Tab 和 Tab 是两条', () => {
  assert.equal(matchEvent(key('ArrowUp'), 'nav.prevBlock'), true)
  assert.equal(matchEvent(key('ArrowUp', { ctrl: true }), 'nav.prevBlock'), false)
  assert.equal(matchEvent(key('ArrowUp', { ctrl: true, shift: true }), 'block.moveUp'), true)
  assert.equal(matchEvent(key('Tab'), 'block.indent'), true)
  assert.equal(matchEvent(key('Tab', { shift: true }), 'block.outdent'), true)
  assert.equal(matchEvent(key('Tab', { shift: true }), 'block.indent'), false)
  assert.equal(matchEvent(key('Tab'), 'inline.bold'), false, '没登记的 id 谁都不匹配')
})