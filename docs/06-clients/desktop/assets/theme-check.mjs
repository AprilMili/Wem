/**
 * 令牌提案的对比度校验（与 e2e/ui-audit.ts collectReadings 同款换算：oklch → 线性 sRGB → WCAG 相对亮度）。
 * 角色名按 docs/06-clients/desktop/08-主题系统设计.md 的 31 个 ColorRole。
 * 跑法：node docs/06-clients/desktop/assets/theme-check.mjs
 */

/** [L, C, H, alpha?] */
export const LIGHT = {
  background: [0.985, 0.004, 75],
  surface: [0.955, 0.006, 75],
  'surface-raised': [1, 0, 0],
  foreground: [0.22, 0.012, 65],
  'muted-foreground': [0.43, 0.012, 65],
  'subtle-foreground': [0.53, 0.01, 65],
  primary: [0.235, 0.012, 65],
  'primary-foreground': [0.985, 0.003, 80],
  muted: [0.93, 0.006, 75],
  accent: [0.905, 0.008, 72],
  success: [0.46, 0.1, 152],
  warning: [0.47, 0.09, 70],
  danger: [0.47, 0.15, 27],
  'danger-foreground': [0.985, 0.003, 80],
  border: [0.81, 0.008, 75],
  'border-subtle': [0.905, 0.006, 75],
  ring: [0.6, 0.012, 65],
  selection: [0.35, 0.012, 65, 0.18],
  overlay: [0.2, 0.012, 65, 0.32],
  'code-bg': [0.95, 0.006, 75],
  'syntax-keyword': [0.42, 0.13, 285],
  'syntax-string': [0.45, 0.09, 145],
  'syntax-number': [0.47, 0.1, 65],
  'syntax-comment': [0.5, 0.008, 70],
  'syntax-variable': [0.42, 0.09, 250],
  'syntax-type': [0.44, 0.08, 195],
  'syntax-property': [0.45, 0.1, 25],
  'syntax-operator': [0.38, 0.008, 65],
  'syntax-meta': [0.45, 0.1, 330],
  'scrollbar-thumb': [0.35, 0.01, 65, 0.18],
  'scrollbar-thumb-hover': [0.35, 0.01, 65, 0.32],
}

export const DARK = {
  background: [0.19, 0.008, 70],
  surface: [0.16, 0.008, 70],
  'surface-raised': [0.285, 0.009, 70],
  foreground: [0.93, 0.006, 75],
  'muted-foreground': [0.76, 0.008, 75],
  'subtle-foreground': [0.66, 0.008, 75],
  primary: [0.92, 0.006, 75],
  'primary-foreground': [0.2, 0.01, 70],
  muted: [0.245, 0.009, 70],
  accent: [0.32, 0.009, 70],
  success: [0.78, 0.1, 152],
  warning: [0.8, 0.09, 80],
  danger: [0.73, 0.12, 27],
  'danger-foreground': [0.18, 0.01, 70],
  border: [0.415, 0.008, 70],
  'border-subtle': [0.34, 0.008, 70],
  ring: [0.63, 0.01, 75],
  selection: [0.92, 0.006, 75, 0.22],
  overlay: [0.05, 0.004, 70, 0.64],
  'code-bg': [0.23, 0.008, 70],
  'syntax-keyword': [0.78, 0.1, 285],
  'syntax-string': [0.78, 0.09, 145],
  'syntax-number': [0.81, 0.09, 70],
  'syntax-comment': [0.65, 0.008, 70],
  'syntax-variable': [0.78, 0.07, 250],
  'syntax-type': [0.79, 0.07, 195],
  'syntax-property': [0.78, 0.09, 25],
  'syntax-operator': [0.85, 0.006, 75],
  'syntax-meta': [0.78, 0.09, 330],
  'scrollbar-thumb': [0.92, 0.006, 75, 0.18],
  'scrollbar-thumb-hover': [0.92, 0.006, 75, 0.34],
}

const encode = (linear) => {
  const value = Math.max(0, Math.min(1, linear))
  return (value <= 0.0031308 ? 12.92 * value : 1.055 * value ** (1 / 2.4) - 0.055) * 255
}

export function toRgba(value) {
  const [l, c, h, alpha = 1] = value
  const rad = (h * Math.PI) / 180
  const a = c * Math.cos(rad)
  const b = c * Math.sin(rad)
  const l1 = l + 0.3963377774 * a + 0.2158037573 * b
  const m1 = l - 0.1055613458 * a - 0.0638541728 * b
  const s1 = l - 0.0894841775 * a - 1.291485548 * b
  const [l3, m3, s3] = [l1 ** 3, m1 ** 3, s1 ** 3]
  return {
    r: encode(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
    g: encode(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
    b: encode(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
    a: alpha,
  }
}

const luminance = (color) => {
  const linear = (channel) => {
    const value = channel / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

const over = (top, base) => ({
  r: top.r * top.a + base.r * (1 - top.a),
  g: top.g * top.a + base.g * (1 - top.a),
  b: top.b * top.a + base.b * (1 - top.a),
  a: 1,
})

const contrast = (one, other) => {
  const [hi, lo] = [luminance(one), luminance(other)].sort((a, b) => b - a)
  return (hi + 0.05) / (lo + 0.05)
}

const hex = (color) =>
  '#' + [color.r, color.g, color.b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')

const SURFACES = ['background', 'surface', 'surface-raised']

/** 08 主题系统设计的 44 对（硬门槛；正文里的 foreground↔code-bg 与代码可读只计一次） */
export function pairSpec() {
  const pairs = []
  for (const surface of SURFACES) {
    pairs.push(['foreground', surface, 4.5, '正文'])
    pairs.push(['muted-foreground', surface, 4.5, '次要文字'])
    pairs.push(['subtle-foreground', surface, 4.5, '弱文字'])
    for (const state of ['success', 'warning', 'danger']) pairs.push([state, surface, 4.5, '状态色当文字'])
    pairs.push(['border', surface, 1.5, '边框可见'])
    pairs.push(['border-subtle', surface, 1.1, '分隔线不消失'])
    pairs.push(['ring', surface, 3.0, '焦点环可见'])
  }
  for (const fill of ['muted', 'accent', 'code-bg']) pairs.push(['foreground', fill, 4.5, '正文'])
  for (const fill of ['muted', 'accent']) pairs.push(['muted-foreground', fill, 4.5, '次要文字'])
  pairs.push(['primary-foreground', 'primary', 4.5, '实底上的字'])
  pairs.push(['danger-foreground', 'danger', 4.5, '实底上的字'])
  pairs.push(['primary', 'background', 3.0, '主操作底可分'])
  for (const syntax of Object.keys(LIGHT).filter((role) => role.startsWith('syntax-'))) {
    pairs.push([syntax, 'code-bg', 4.5, '代码可读'])
  }
  return pairs
}

/** 审计之外、样张里确实出现的配对（不降低门槛，仅记录） */
export function extraPairs() {
  return [
    ['warning', 'warning@10%-surface', 4.5],
    ['danger', 'danger@10%-surface', 4.5],
    ['success', 'success@10%-surface', 4.5],
    ['success', 'success@10%-code-bg', 4.5],
    ['danger', 'danger@10%-code-bg', 4.5],
    ['warning', 'warning@10%-background', 4.5],
    ['danger', 'warning@10%-background', 4.5],
    ['muted-foreground', 'muted', 4.5],
    ['foreground', 'muted', 4.5],
    ['foreground', 'surface-raised', 4.5],
    ['foreground', 'accent', 4.5],
    ['muted-foreground', 'accent', 4.5],
    ['warning', 'muted', 4.5],
    ['primary', 'surface', 4.5],
    ['primary', 'surface-raised', 4.5],
  ]
}

function mixOn(role, pct, baseRole, T) {
  const top = toRgba(T[role])
  const base = toRgba(T[baseRole])
  return over({ ...top, a: pct / 100 }, base)
}

function resolve(role, T) {
  if (!role.includes('@')) return toRgba(T[role])
  const [ink, spec] = role.split('@')
  const cut = spec.indexOf('-')
  return mixOn(ink, Number.parseFloat(spec.slice(0, cut)), spec.slice(cut + 1), T)
}

export function check(mode, T, pairs) {
  const rows = []
  for (const [a, b, min, label] of pairs) {
    let ca = toRgba(T[a])
    let cb = resolve(b, T)
    if (ca.a < 1) ca = over(ca, cb)
    if (cb.a < 1) cb = over(cb, toRgba(T.background))
    const ratio = contrast(ca, cb)
    rows.push({ a, b, ratio, min, label, ok: ratio >= min - 0.005 })
  }
  return rows
}

const modes = { light: LIGHT, dark: DARK }
let failed = 0
for (const [mode, T] of Object.entries(modes)) {
  console.log(`\n=== ${mode} ===`)
  const opaque = Object.entries(T).filter(([, v]) => (v[3] ?? 1) === 1)
  console.log(
    opaque
      .map(([role, v]) => `${role}=${hex(toRgba(v))}`)
      .join('  '),
  )
  const pairs = pairSpec()
  const unique = new Set(pairs.map(([a, b, min]) => `${a}|${b}|${min}`)).size
  console.log(`对子数 ${pairs.length}（去重 ${unique}；口径 44：正文 6 + 次要 5 + 弱文字 3 + 实底字 2 + 状态 9 + 主操作底 1 + 边框 3 + 分隔线 3 + 焦点环 3 + 代码 9；foreground↔code-bg 只计一次）`)
  const rows = check(mode, T, pairs)
  for (const row of rows.filter((r) => !r.ok)) {
    failed += 1
    console.log(`  FAIL ${row.a} on ${row.b} = ${row.ratio.toFixed(2)} (<${row.min}) ${row.label}`)
  }
  const minByLabel = new Map()
  for (const row of rows) {
    const cur = minByLabel.get(row.label)
    if (cur === undefined || row.ratio < cur.ratio) minByLabel.set(row.label, row)
  }
  for (const [, row] of minByLabel) {
    console.log(`  ${row.ok ? 'ok  ' : 'FAIL'} ${row.label.padEnd(8)} 最差 ${row.a} on ${row.b} = ${row.ratio.toFixed(2)} (≥${row.min})`)
  }
  for (const [a, b, min] of extraPairs()) {
    let ca = toRgba(T[a])
    let cb = resolve(b, T)
    const ratio = contrast(ca, cb)
    console.log(`  ${ratio >= min ? 'ok  ' : 'WARN'} 额外 ${a} on ${b} = ${ratio.toFixed(2)} (≥${min})`)
  }
}
console.log(failed === 0 ? '\n全部硬门槛通过' : `\n${failed} 对未过`)
process.exitCode = failed === 0 ? 0 : 1
