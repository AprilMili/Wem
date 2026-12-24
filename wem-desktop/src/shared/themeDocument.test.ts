import assert from 'node:assert/strict'
import { test } from 'node:test'
import { luminance, parseColor, toHex } from './color.ts'
import {
  BUILTIN_THEME_ID,
  COLOR_ROLES,
  CONTRAST_PAIRS,
  MAX_THEME_BYTES,
  builtinBackground,
  formatThemeIssues,
  normalizeThemeSetting,
  parseTokensCss,
  readThemeSetting,
  resolveMode,
  validateTheme,
  type ThemeIssue,
} from './themeDocument.ts'
import { builtinDocument, builtinTokensCss } from '../renderer/test/themeFixtures.ts'

function schemaIssues(issues: readonly ThemeIssue[]): Array<{ path: string; message: string }> {
  return issues.flatMap((issue) => (issue.kind === 'schema' ? [{ path: issue.path, message: issue.message }] : []))
}

test('内置 wem 从 tokens.css 读出：31 个角色、每模式 44 对对比度、亮暗齐备', () => {
  assert.equal(COLOR_ROLES.length, 31)
  assert.equal(CONTRAST_PAIRS.length, 44)
  const parsed = parseTokensCss(builtinTokensCss())
  for (const mode of ['light', 'dark'] as const) {
    assert.deepEqual(Object.keys(parsed[mode].colors).sort(), [...COLOR_ROLES].sort(), `${mode} 半边必须正好 31 个角色`)
    assert.notEqual(parsed[mode].shadows?.md, undefined)
  }
  const result = validateTheme(builtinDocument())
  assert.equal(result.ok, true)
  if (result.ok) {
    assert.equal(result.document.id, BUILTIN_THEME_ID)
    assert.deepEqual(result.document.tokens.dark.shadows, parsed.dark.shadows)
  }
})

test('亮暗成对：少一个角色就报缺的名字', () => {
  const doc = structuredClone(builtinDocument()) as unknown as { tokens: { dark: { colors: Record<string, string> } } }
  delete doc.tokens.dark.colors.danger
  const result = validateTheme(doc)
  assert.equal(result.ok, false)
  if (result.ok) return
  const issue = schemaIssues(result.issues).find((item) => item.path === 'tokens.dark.colors.danger')
  assert.ok(issue, '要指出缺的是哪半边哪个角色')
  assert.match(issue.message, /缺少角色 danger/)
})

test('颜色语法：var()、url()、命名色、hsl()、截断的 hex 都拒', () => {
  for (const bad of ['var(--danger)', 'url(https://example.com/x.png)', 'red', 'hsl(30 10% 50%)', '#12']) {
    const doc = structuredClone(builtinDocument())
    doc.tokens.light.colors.foreground = bad
    const result = validateTheme(doc)
    assert.equal(result.ok, false, `${bad} 不该通过`)
    if (result.ok) continue
    const issue = schemaIssues(result.issues).find((item) => item.path === 'tokens.light.colors.foreground')
    assert.ok(issue, `${bad} 的问题要落到那个角色上`)
  }
})

test('不透明角色不许带 alpha，四个半透明角色可以', () => {
  const opaque = structuredClone(builtinDocument())
  opaque.tokens.light.colors.foreground = 'rgba(0, 0, 0, 0.5)'
  const rejected = validateTheme(opaque)
  assert.equal(rejected.ok, false)
  if (!rejected.ok) {
    const issue = schemaIssues(rejected.issues).find((item) => item.path === 'tokens.light.colors.foreground')
    assert.ok(issue)
    assert.match(issue.message, /必须不透明/)
  }
  const translucent = structuredClone(builtinDocument())
  translucent.tokens.light.colors.selection = 'rgba(0, 0, 0, 0.2)'
  assert.equal(validateTheme(translucent).ok, true)
})

test('字体白名单、圆角范围、动效范围与先后、阴影层数', () => {
  const fonts = structuredClone(builtinDocument())
  fonts.fonts = { sans: "'Noto Sans SC Variable', 'Geist Variable', sans-serif", mono: "'JetBrains Mono Variable', monospace" }
  assert.equal(validateTheme(fonts).ok, true)

  const urlFont = structuredClone(fonts)
  urlFont.fonts = { sans: 'url(https://example.com/a.woff2)' }
  const urlResult = validateTheme(urlFont)
  assert.equal(urlResult.ok, false)
  if (!urlResult.ok) assert.ok(schemaIssues(urlResult.issues).some((item) => item.path === 'fonts.sans'))

  const unknownFont = structuredClone(fonts)
  unknownFont.fonts = { sans: 'Comic Sans MS' }
  assert.equal(validateTheme(unknownFont).ok, false)

  const radius = structuredClone(builtinDocument())
  radius.radius = 17
  const radiusResult = validateTheme(radius)
  assert.equal(radiusResult.ok, false)
  if (!radiusResult.ok) assert.ok(schemaIssues(radiusResult.issues).some((item) => item.path === 'radius'))

  const tooFast = structuredClone(builtinDocument())
  tooFast.motion = { fastMs: 20 }
  assert.equal(validateTheme(tooFast).ok, false)

  const reversed = structuredClone(builtinDocument())
  reversed.motion = { fastMs: 300, slowMs: 200 }
  const reversedResult = validateTheme(reversed)
  assert.equal(reversedResult.ok, false)
  if (!reversedResult.ok) assert.ok(schemaIssues(reversedResult.issues).some((item) => item.path === 'motion'))

  const twoLayers = structuredClone(builtinDocument())
  twoLayers.tokens.light.shadows = { md: '0 1px 2px rgba(0, 0, 0, 0.08), 0 6px 16px rgba(0, 0, 0, 0.08)' }
  assert.equal(validateTheme(twoLayers).ok, true)

  const threeLayers = structuredClone(builtinDocument())
  threeLayers.tokens.light.shadows = {
    md: '0 1px 2px rgba(0, 0, 0, 0.08), 0 2px 4px rgba(0, 0, 0, 0.08), 0 4px 8px rgba(0, 0, 0, 0.08)',
  }
  const threeResult = validateTheme(threeLayers)
  assert.equal(threeResult.ok, false)
  if (!threeResult.ok) assert.ok(schemaIssues(threeResult.issues).some((item) => item.path === 'tokens.light.shadows.md'))
})

test('未知字段拒绝：顶层与颜色角色都点名', () => {
  const extraTop = builtinDocument() as unknown as Record<string, unknown>
  extraTop.colour = {}
  const topResult = validateTheme(extraTop)
  assert.equal(topResult.ok, false)
  if (!topResult.ok) assert.ok(schemaIssues(topResult.issues).some((item) => item.path === 'colour' && /未知字段/.test(item.message)))

  const extraRole = structuredClone(builtinDocument())
  ;(extraRole.tokens.light.colors as Record<string, string>).brand = '#ff0000'
  const roleResult = validateTheme(extraRole)
  assert.equal(roleResult.ok, false)
  if (!roleResult.ok) {
    assert.ok(schemaIssues(roleResult.issues).some((item) => item.path === 'tokens.light.colors.brand' && /未知角色/.test(item.message)))
  }
})

test('超过 64KB、不是对象、不是合法 JSON 各自说清原因', () => {
  const oversized = validateTheme('x'.repeat(MAX_THEME_BYTES + 1))
  assert.equal(oversized.ok, false)
  if (!oversized.ok) assert.ok(schemaIssues(oversized.issues)[0]?.message.includes('64 KB'))

  const broken = validateTheme('{ broken')
  assert.equal(broken.ok, false)
  if (!broken.ok) assert.ok(schemaIssues(broken.issues)[0]?.message.includes('不是合法 JSON'))

  const array = validateTheme('[]')
  assert.equal(array.ok, false)
  if (!array.ok) assert.ok(schemaIssues(array.issues)[0]?.message.includes('JSON 对象'))
})

test('对比度不足：点名角色对与差值，按差得最多排前面', () => {
  const doc = structuredClone(builtinDocument())
  doc.tokens.light.colors['muted-foreground'] = 'oklch(0.84 0.012 65)'
  doc.tokens.dark.colors['danger-foreground'] = doc.tokens.dark.colors.danger
  const result = validateTheme(doc)
  assert.equal(result.ok, false)
  if (result.ok) return
  assert.ok(result.issues.every((issue) => issue.kind === 'contrast'))
  const contrast = result.issues.flatMap((issue) => (issue.kind === 'contrast' ? [issue] : []))
  for (let index = 1; index < contrast.length; index++) {
    assert.ok(contrast[index - 1].shortfall >= contrast[index].shortfall, '差值大的排前面')
  }
  const muted = contrast.find((item) => item.mode === 'light' && item.a === 'muted-foreground' && item.b === 'surface')
  assert.ok(muted, '亮色 muted-foreground 对 surface 必须报出来')
  assert.equal(muted.min, 4.5)
  assert.ok(muted.shortfall > 0)
  assert.ok(Math.abs(muted.ratio + muted.shortfall - muted.min) < 1e-9)

  const danger = contrast.find((item) => item.mode === 'dark' && item.a === 'danger-foreground' && item.b === 'danger')
  assert.ok(danger, '暗色 danger-foreground 对 danger 必须报出来')
  assert.ok(Math.abs(danger.ratio - 1) < 1e-6)
  assert.ok(Math.abs(danger.shortfall - 3.5) < 1e-3)

  const report = formatThemeIssues('ocean', result.issues).join('\n')
  assert.match(report, /主题「ocean」没有通过/)
  assert.match(report, /light：muted-foreground 对 surface 只有 \d+\.\d{2}:1，要求 ≥ 4\.5:1（差 \d+\.\d{2}）/)
  assert.match(report, /dark：danger-foreground 对 danger 只有 1\.00:1，要求 ≥ 4\.5:1（差 3\.50）/)
})

test('设置白名单与默认值，主进程首屏底色取 tokens.css 的 background', () => {
  assert.deepEqual(readThemeSetting({ id: 'wem', mode: 'dark' }), { id: 'wem', mode: 'dark' })
  assert.equal(readThemeSetting({ id: 'ocean', mode: 'dark' }), null)
  assert.equal(readThemeSetting({ id: 'wem', mode: 'auto' }), null)
  assert.equal(readThemeSetting('dark'), null)
  assert.deepEqual(normalizeThemeSetting(undefined), { id: BUILTIN_THEME_ID, mode: 'system' })
  assert.equal(resolveMode('system', true), 'dark')
  assert.equal(resolveMode('light', true), 'light')

  const css = builtinTokensCss()
  const light = parseColor(builtinBackground(css, 'light'))
  const dark = parseColor(builtinBackground(css, 'dark'))
  assert.ok(light !== null && dark !== null)
  assert.ok(luminance(light) > luminance(dark), '亮色背景要比暗色亮')
  assert.notEqual(toHex(light), toHex(dark))
  assert.throws(() => builtinBackground(':root { --foreground: #000000 }', 'light'), /缺少 --background/)
})