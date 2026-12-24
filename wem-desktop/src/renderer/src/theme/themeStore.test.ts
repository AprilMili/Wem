import assert from 'node:assert/strict'
import { beforeEach, test } from 'node:test'
import '../../test/storeHarness.ts'
import { builtinDocument } from '../../test/themeFixtures.ts'
import { BUILTIN_THEME_ID, formatThemeIssues } from '../../../shared/themeDocument.ts'

const { useThemeStore } = await import('./themeStore')

beforeEach(() => {
  useThemeStore.getState().resetForTest()
})

test('缺角色的主题文档被拒：报出缺的名字，当前主题不变', () => {
  const doc = structuredClone(builtinDocument()) as unknown as { tokens: { dark: { colors: Record<string, string> } } }
  delete doc.tokens.dark.colors.danger
  const accepted = useThemeStore.getState().loadDocument(doc)
  assert.equal(accepted, false)
  const state = useThemeStore.getState()
  assert.equal(state.id, BUILTIN_THEME_ID)
  assert.equal(state.document, null)
  const report = formatThemeIssues('ocean', state.issues).join('\n')
  assert.match(report, /tokens\.dark\.colors\.danger：缺少角色 danger/)
})

test('对比度不够的主题文档被拒：报告点名角色对与差值，当前主题不变', () => {
  const doc = structuredClone(builtinDocument())
  doc.tokens.light.colors['muted-foreground'] = 'oklch(0.84 0.012 65)'
  const accepted = useThemeStore.getState().loadDocument(JSON.stringify(doc))
  assert.equal(accepted, false)
  const state = useThemeStore.getState()
  assert.equal(state.id, BUILTIN_THEME_ID)
  assert.equal(state.document, null)
  assert.ok(state.issues.length > 0)
  assert.ok(state.issues.every((issue) => issue.kind === 'contrast'))
  const report = formatThemeIssues('ocean', state.issues).join('\n')
  assert.match(report, /light：muted-foreground 对 (?:background|surface|surface-raised) 只有 \d+\.\d{2}:1，要求 ≥ 4\.5:1（差 \d+\.\d{2}）/)
})

test('语法不对、带 URL、超 64KB 的原文都进不了 store，当前主题不变', () => {
  const withUrl = structuredClone(builtinDocument())
  withUrl.tokens.dark.colors.foreground = 'url(https://example.com/x)'
  const payloads: unknown[] = [
    '{ broken',
    JSON.stringify(withUrl),
    'x'.repeat(64 * 1024 + 1),
  ]
  for (const raw of payloads) {
    assert.equal(useThemeStore.getState().loadDocument(raw), false)
    const state = useThemeStore.getState()
    assert.equal(state.id, BUILTIN_THEME_ID)
    assert.equal(state.document, null)
    assert.ok(state.issues.length > 0)
  }
})

test('通过校验的文件主题写进状态，id 与文档跟着换', () => {
  const doc = builtinDocument()
  doc.id = 'ocean'
  doc.name = '海洋'
  const accepted = useThemeStore.getState().loadDocument(JSON.stringify(doc))
  assert.equal(accepted, true)
  const state = useThemeStore.getState()
  assert.equal(state.id, 'ocean')
  assert.deepEqual(state.document, doc)
  assert.deepEqual(state.issues, [])
})

test('setMode 立刻改 resolved；没有 matchMedia 时 system 落 light', () => {
  useThemeStore.getState().setMode('dark')
  assert.equal(useThemeStore.getState().resolved, 'dark')
  useThemeStore.getState().setMode('system')
  assert.equal(useThemeStore.getState().resolved, 'light')
})