/**
 * 重块懒挂载的账本（node --test）：编辑器卸载 reset 后激活史和实测高度都清空，重开长文档重新懒挂。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import '../../../../test/editorHarness.ts'

const {
  activateHeavyBlock,
  heavyPlaceholderHeight,
  isHeavyActivated,
  rememberHeavyHeight,
  resetHeavyBlocks,
} = await import('./heavy.ts')

test('编辑器卸载时 reset 清空激活史和实测高度：重开长文档重新按视口懒挂', () => {
  const block: BlockNodeView = {
    id: 'c1',
    type: 'code_block',
    content: 'x',
    props: { language: 'plaintext' },
    children: [],
  }
  activateHeavyBlock('c1')
  assert.equal(isHeavyActivated('c1'), true)

  const globals = globalThis as unknown as { CSS?: unknown; document?: unknown }
  const previousCSS = globals.CSS
  const previousDocument = globals.document
  try {
    globals.CSS = { escape: (value: string) => value }
    // 只给 rememberHeavyHeight 量一次高：拿不到 .cm-line 就不校准整类估计，只落一条实测
    globals.document = {
      querySelector: () => ({
        getBoundingClientRect: () => ({ height: 123 }),
        querySelector: () => null,
      }),
    }
    rememberHeavyHeight(block)
    assert.equal(heavyPlaceholderHeight(block), 123, '量到的真实高度进了实测表')

    resetHeavyBlocks()
    assert.equal(isHeavyActivated('c1'), false, '激活史清空')
    assert.equal(heavyPlaceholderHeight(block), 74, '实测清掉后回落初值估计 51 + 23×1')
  } finally {
    if (previousCSS === undefined) delete globals.CSS
    else globals.CSS = previousCSS
    if (previousDocument === undefined) delete globals.document
    else globals.document = previousDocument
  }
})