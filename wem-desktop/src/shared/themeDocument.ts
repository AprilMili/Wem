/**
 * 主题文档：31 个颜色角色的亮暗两半、手写校验器、内置主题从 tokens.css 的读取。
 *
 * 主题文件是外部数据：未知字段直接拒绝，颜色只收 hex、rgb()/rgba()、oklch()，
 * 字符串里出现 var/url/@import/expression、分号或反斜杠一律拒绝；不透明角色不许带 alpha。
 * 校验通过之后才按 CONTRAST_PAIRS 算对比度（每个模式 44 对），问题按差得最多的排前面。
 * 内置 wem 的数值只在 tokens.css 一份：parseTokensCss 把它读成同一形状，再走 validateTheme。
 */

import { contrastRatio, over, parseColor, type Rgba } from './color.ts'

export type Mode = 'light' | 'dark'
export type ThemeMode = 'system' | 'light' | 'dark'
export const THEME_MODES: readonly ThemeMode[] = ['system', 'light', 'dark']
export const BUILTIN_THEME_ID = 'wem'

/** 存在 desktop-config.json 里的显示偏好：哪套主题 + 用哪半边（system 跟着系统） */
export interface ThemeSetting {
  id: string
  mode: ThemeMode
}

export const COLOR_ROLES = [
  'background',
  'surface',
  'surface-raised',
  'foreground',
  'muted-foreground',
  'subtle-foreground',
  'primary',
  'primary-foreground',
  'muted',
  'accent',
  'success',
  'warning',
  'danger',
  'danger-foreground',
  'border',
  'border-subtle',
  'ring',
  'selection',
  'overlay',
  'code-bg',
  'syntax-keyword',
  'syntax-string',
  'syntax-number',
  'syntax-comment',
  'syntax-variable',
  'syntax-type',
  'syntax-property',
  'syntax-operator',
  'syntax-meta',
  'scrollbar-thumb',
  'scrollbar-thumb-hover',
] as const

export type ColorRole = (typeof COLOR_ROLES)[number]

/** 允许带 alpha、不参与对比度约束的四个角色 */
export const TRANSLUCENT_ROLES: ReadonlySet<string> = new Set([
  'selection',
  'overlay',
  'scrollbar-thumb',
  'scrollbar-thumb-hover',
])

export interface ThemeShadows {
  sm?: string
  md?: string
}

export interface ThemeTokens {
  colors: Record<ColorRole, string>
  shadows?: ThemeShadows
}

export interface ThemeDocument {
  format: 1
  id: string
  name: string
  author: string
  version: string
  tokens: Record<Mode, ThemeTokens>
  fonts?: { sans?: string; mono?: string }
  radius?: number
  motion?: { fastMs?: number; slowMs?: number }
  density?: 'comfortable' | 'compact'
}

export type ThemeIssue =
  | { kind: 'schema'; path: string; message: string }
  | { kind: 'contrast'; mode: Mode; a: ColorRole; b: ColorRole; ratio: number; min: number; shortfall: number }

export interface ContrastPair {
  a: ColorRole
  b: ColorRole
  min: number
}

const SURFACES: readonly ColorRole[] = ['background', 'surface', 'surface-raised']
const SYNTAX_ROLES = COLOR_ROLES.filter((role): role is ColorRole => role.startsWith('syntax-'))

function buildContrastPairs(): ContrastPair[] {
  const pairs: ContrastPair[] = []
  const push = (a: ColorRole, b: ColorRole, min: number): void => {
    pairs.push({ a, b, min })
  }
  for (const surface of SURFACES) {
    push('foreground', surface, 4.5)
    push('muted-foreground', surface, 4.5)
    push('subtle-foreground', surface, 4.5)
    push('success', surface, 4.5)
    push('warning', surface, 4.5)
    push('danger', surface, 4.5)
    push('border', surface, 1.5)
    push('border-subtle', surface, 1.1)
    push('ring', surface, 3.0)
  }
  push('foreground', 'muted', 4.5)
  push('foreground', 'accent', 4.5)
  push('muted-foreground', 'muted', 4.5)
  push('muted-foreground', 'accent', 4.5)
  push('primary-foreground', 'primary', 4.5)
  push('danger-foreground', 'danger', 4.5)
  push('primary', 'background', 3.0)
  push('foreground', 'code-bg', 4.5)
  for (const syntax of SYNTAX_ROLES) push(syntax, 'code-bg', 4.5)
  return pairs
}

/** 44 对硬门槛（08 第二节的配对表，foreground/code-bg 只算一次） */
export const CONTRAST_PAIRS: readonly ContrastPair[] = buildContrastPairs()

/** 主题文件大小上限：64 KB */
export const MAX_THEME_BYTES = 64 * 1024

const TOP_LEVEL_KEYS = ['format', 'id', 'name', 'author', 'version', 'tokens', 'fonts', 'radius', 'motion', 'density']
const TOKEN_KEYS = ['colors', 'shadows']
const SHADOW_KEYS = ['sm', 'md']
const FONT_KEYS = ['sans', 'mono']
const MOTION_KEYS = ['fastMs', 'slowMs']
const FONT_FAMILIES = ['Geist Variable', 'Noto Sans SC Variable', 'JetBrains Mono Variable']
const GENERIC_FAMILIES = [
  'serif',
  'sans-serif',
  'monospace',
  'cursive',
  'fantasy',
  'system-ui',
  'ui-serif',
  'ui-sans-serif',
  'ui-monospace',
  'ui-rounded',
  'emoji',
  'math',
  'fangsong',
]
const ALLOWED_COLOR_SYNTAX = /^(#[0-9a-fA-F]{3}|#[0-9a-fA-F]{6}|rgba?\([^()]*\)|oklch\([^()]*\))$/
const FORBIDDEN_VALUE = /var\(|url\(|@import|expression|;|\\/i
const ID_PATTERN = /^[a-z0-9][a-z0-9-]{1,39}$/
const VERSION_PATTERN = /^\d+\.\d+\.\d+$/
const SHADOW_LENGTH = /^(?:0|-?\d+(?:\.\d+)?px)$/

type ThemeResult = { ok: true; document: ThemeDocument } | { ok: false; issues: ThemeIssue[] }

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** 按顶层逗号切开（括号里的逗号属于颜色函数） */
function splitLayers(value: string): string[] {
  const layers: string[] = []
  let depth = 0
  let start = 0
  for (let index = 0; index < value.length; index++) {
    const char = value[index]
    if (char === '(') depth += 1
    else if (char === ')') depth -= 1
    else if (char === ',' && depth === 0) {
      layers.push(value.slice(start, index).trim())
      start = index + 1
    }
  }
  layers.push(value.slice(start).trim())
  return layers
}

/** 阴影的一层：最多四个像素长度（x y blur spread）再加一个颜色；x/y 不可省，blur/spread 可省 */
function isShadowLayer(layer: string): boolean {
  const match = /^((?:[-0-9.]+px|0)\s+){2,4}(.+)$/.exec(layer.trim())
  if (match === null) return false
  const head = layer.trim().slice(0, layer.trim().length - match[2].length).trim().split(/\s+/)
  if (head.length < 2 || head.length > 4) return false
  if (!head.every((part) => SHADOW_LENGTH.test(part))) return false
  const color = match[2].trim()
  if (FORBIDDEN_VALUE.test(color) || !ALLOWED_COLOR_SYNTAX.test(color)) return false
  return parseColor(color) !== null
}

function isShadowValue(value: string): boolean {
  if (FORBIDDEN_VALUE.test(value)) return false
  const layers = splitLayers(value)
  if (layers.length === 0 || layers.length > 2) return false
  return layers.every(isShadowLayer)
}

function isFontStack(value: string): boolean {
  if (value.trim() === '' || FORBIDDEN_VALUE.test(value)) return false
  const families = value.split(',').map((part) => part.trim().replace(/^['"]|['"]$/g, ''))
  return families.every((family) => FONT_FAMILIES.includes(family) || GENERIC_FAMILIES.includes(family))
}

/** 校验一个颜色字符串：禁写法、语法范围、能否换算；不透明角色不许 alpha < 1 */
function checkColor(role: ColorRole, value: string): { issue?: string; color: Rgba | null } {
  if (FORBIDDEN_VALUE.test(value)) return { issue: '颜色里不允许 var()、url()、@import、expression、分号或反斜杠', color: null }
  if (!ALLOWED_COLOR_SYNTAX.test(value)) {
    return { issue: '颜色只接受 #rgb / #rrggbb / rgb() / rgba() / oklch()', color: null }
  }
  const color = parseColor(value)
  if (color === null) return { issue: '颜色换算不出 sRGB', color: null }
  if (!TRANSLUCENT_ROLES.has(role) && color.a < 1) {
    return { issue: '这个角色参与对比度约束，必须不透明', color }
  }
  return { color }
}

function validateDocument(root: Record<string, unknown>, issues: ThemeIssue[]): ThemeDocument | null {
  for (const key of Object.keys(root)) {
    if (!TOP_LEVEL_KEYS.includes(key)) issues.push({ kind: 'schema', path: key, message: `未知字段 ${key}` })
  }
  if (root.format !== 1) issues.push({ kind: 'schema', path: 'format', message: 'format 必须是 1' })
  const readString = (key: string, min: number, max: number): string => {
    const value = root[key]
    if (typeof value !== 'string') {
      issues.push({ kind: 'schema', path: key, message: `${key} 必须是字符串` })
      return ''
    }
    if (value.length < min || value.length > max) {
      issues.push({ kind: 'schema', path: key, message: `${key} 长度必须在 ${min}–${max} 之间` })
    }
    return value
  }
  const id = readString('id', 2, 40)
  if (id !== '' && !ID_PATTERN.test(id)) {
    issues.push({ kind: 'schema', path: 'id', message: 'id 只能是小写字母、数字与连字符，且以字母或数字开头' })
  }
  const name = readString('name', 1, 40)
  const author = readString('author', 1, 60)
  const version = readString('version', 0, 40)
  if (version !== '' && !VERSION_PATTERN.test(version)) {
    issues.push({ kind: 'schema', path: 'version', message: 'version 必须是 x.y.z' })
  }

  const tokens: Record<Mode, ThemeTokens> = {
    light: { colors: {} as Record<ColorRole, string> },
    dark: { colors: {} as Record<ColorRole, string> },
  }
  const parsedColors: Record<Mode, Partial<Record<ColorRole, Rgba>>> = { light: {}, dark: {} }
  const rawTokens = root.tokens
  if (!isRecord(rawTokens)) {
    issues.push({ kind: 'schema', path: 'tokens', message: 'tokens 必须是 { light, dark } 对象' })
  } else {
    for (const key of Object.keys(rawTokens)) {
      if (key !== 'light' && key !== 'dark') {
        issues.push({ kind: 'schema', path: `tokens.${key}`, message: `未知字段 ${key}` })
      }
    }
    for (const mode of ['light', 'dark'] as const) {
      const block = rawTokens[mode]
      if (!isRecord(block)) {
        issues.push({ kind: 'schema', path: `tokens.${mode}`, message: `缺少 ${mode} 半边` })
        continue
      }
      for (const key of Object.keys(block)) {
        if (!TOKEN_KEYS.includes(key)) {
          issues.push({ kind: 'schema', path: `tokens.${mode}.${key}`, message: `未知字段 ${key}` })
        }
      }
      const colors = block.colors
      if (!isRecord(colors)) {
        issues.push({ kind: 'schema', path: `tokens.${mode}.colors`, message: '缺少 colors' })
      } else {
        for (const key of Object.keys(colors)) {
          if (!(COLOR_ROLES as readonly string[]).includes(key)) {
            issues.push({ kind: 'schema', path: `tokens.${mode}.colors.${key}`, message: `未知角色 ${key}` })
          }
        }
        for (const role of COLOR_ROLES) {
          const value = colors[role]
          const path = `tokens.${mode}.colors.${role}`
          if (value === undefined) {
            issues.push({ kind: 'schema', path, message: `缺少角色 ${role}` })
            continue
          }
          if (typeof value !== 'string') {
            issues.push({ kind: 'schema', path, message: `${role} 必须是颜色字符串` })
            continue
          }
          const checked = checkColor(role, value)
          if (checked.issue !== undefined) {
            issues.push({ kind: 'schema', path, message: `${role}：${checked.issue}` })
          }
          if (checked.color !== null) parsedColors[mode][role] = checked.color
          tokens[mode].colors[role] = value
        }
      }
      const shadows = block.shadows
      if (shadows !== undefined) {
        if (!isRecord(shadows)) {
          issues.push({ kind: 'schema', path: `tokens.${mode}.shadows`, message: 'shadows 必须是 { sm, md } 对象' })
        } else {
          const parsed: ThemeShadows = {}
          for (const key of Object.keys(shadows)) {
            if (!SHADOW_KEYS.includes(key)) {
              issues.push({ kind: 'schema', path: `tokens.${mode}.shadows.${key}`, message: `未知字段 ${key}` })
            }
          }
          for (const key of ['sm', 'md'] as const) {
            const value = shadows[key]
            if (value === undefined) continue
            if (typeof value !== 'string' || !isShadowValue(value)) {
              issues.push({
                kind: 'schema',
                path: `tokens.${mode}.shadows.${key}`,
                message: '阴影只接受像素长度加允许的颜色，至多两层',
              })
              continue
            }
            parsed[key] = value
          }
          tokens[mode].shadows = parsed
        }
      }
    }
  }

  const fonts = root.fonts
  if (fonts !== undefined) {
    if (!isRecord(fonts)) {
      issues.push({ kind: 'schema', path: 'fonts', message: 'fonts 必须是 { sans, mono } 对象' })
    } else {
      for (const key of Object.keys(fonts)) {
        if (!FONT_KEYS.includes(key)) issues.push({ kind: 'schema', path: `fonts.${key}`, message: `未知字段 ${key}` })
      }
      for (const key of ['sans', 'mono'] as const) {
        const value = fonts[key]
        if (value === undefined) continue
        if (typeof value !== 'string' || !isFontStack(value)) {
          issues.push({
            kind: 'schema',
            path: `fonts.${key}`,
            message: '字体只允许随产物打包的三支族名与通用族关键词，不接受 URL 与 @font-face',
          })
        }
      }
    }
  }

  const radius = root.radius
  if (radius !== undefined && (typeof radius !== 'number' || !Number.isFinite(radius) || radius < 0 || radius > 16)) {
    issues.push({ kind: 'schema', path: 'radius', message: 'radius 必须在 0–16（px）之间' })
  }

  const motion = root.motion
  if (motion !== undefined) {
    if (!isRecord(motion)) {
      issues.push({ kind: 'schema', path: 'motion', message: 'motion 必须是 { fastMs, slowMs } 对象' })
    } else {
      for (const key of Object.keys(motion)) {
        if (!MOTION_KEYS.includes(key)) issues.push({ kind: 'schema', path: `motion.${key}`, message: `未知字段 ${key}` })
      }
      for (const key of ['fastMs', 'slowMs'] as const) {
        const value = motion[key]
        if (value === undefined) continue
        if (typeof value !== 'number' || !Number.isFinite(value) || value < 50 || value > 500) {
          issues.push({ kind: 'schema', path: `motion.${key}`, message: `${key} 必须在 50–500（ms）之间` })
        }
      }
      const fast = typeof motion.fastMs === 'number' ? motion.fastMs : 120
      const slow = typeof motion.slowMs === 'number' ? motion.slowMs : 200
      if (fast > slow) issues.push({ kind: 'schema', path: 'motion', message: 'fastMs 不能大于 slowMs' })
    }
  }

  const density = root.density
  if (density !== undefined && density !== 'comfortable' && density !== 'compact') {
    issues.push({ kind: 'schema', path: 'density', message: 'density 只能是 comfortable 或 compact' })
  }

  if (issues.length > 0) return null

  return {
    format: 1,
    id,
    name,
    author,
    version,
    tokens,
    ...(fonts === undefined ? {} : { fonts: fonts as { sans?: string; mono?: string } }),
    ...(radius === undefined ? {} : { radius: radius as number }),
    ...(motion === undefined ? {} : { motion: motion as { fastMs?: number; slowMs?: number } }),
    ...(density === undefined ? {} : { density: density as 'comfortable' | 'compact' }),
  }
}

/** 校验一份主题（已解析的对象或主题文件原文）：三步——大小与 JSON、结构与值、对比度 */
export function validateTheme(raw: unknown): ThemeResult {
  const issues: ThemeIssue[] = []
  let value: unknown = raw
  if (typeof raw === 'string') {
    const bytes = new TextEncoder().encode(raw).length
    if (bytes > MAX_THEME_BYTES) {
      return {
        ok: false,
        issues: [{ kind: 'schema', path: '', message: `主题文件超过 ${MAX_THEME_BYTES / 1024} KB 上限（${bytes} 字节）` }],
      }
    }
    try {
      value = JSON.parse(raw)
    } catch (error) {
      return {
        ok: false,
        issues: [{ kind: 'schema', path: '', message: `不是合法 JSON：${error instanceof Error ? error.message : String(error)}` }],
      }
    }
  }
  if (!isRecord(value)) {
    return { ok: false, issues: [{ kind: 'schema', path: '', message: '主题必须是一个 JSON 对象' }] }
  }
  const document = validateDocument(value, issues)
  if (document === null) return { ok: false, issues }

  type ContrastIssue = Extract<ThemeIssue, { kind: 'contrast' }>
  const contrastIssues: ContrastIssue[] = []
  for (const mode of ['light', 'dark'] as const) {
    const colors = document.tokens[mode].colors
    const parsed: Partial<Record<ColorRole, Rgba>> = {}
    for (const role of COLOR_ROLES) parsed[role] = parseColor(colors[role]) ?? undefined
    for (const pair of CONTRAST_PAIRS) {
      const one = parsed[pair.a]
      const other = parsed[pair.b]
      if (one === undefined || other === undefined) continue
      const ratio = contrastRatio(over(one, other), other)
      if (ratio >= pair.min - 0.005) continue
      contrastIssues.push({
        kind: 'contrast',
        mode,
        a: pair.a,
        b: pair.b,
        ratio,
        min: pair.min,
        shortfall: pair.min - ratio,
      })
    }
  }
  if (contrastIssues.length > 0) {
    contrastIssues.sort((left, right) => right.shortfall - left.shortfall)
    return { ok: false, issues: contrastIssues }
  }
  return { ok: true, document }
}

/** 校验报告：点名角色对与差值，失败原因按差得最多的排前面 */
export function formatThemeIssues(name: string, issues: readonly ThemeIssue[]): string[] {
  const lines = [`主题「${name}」没有通过：`]
  for (const issue of issues) {
    if (issue.kind === 'contrast') {
      lines.push(
        `${issue.mode}：${issue.a} 对 ${issue.b} 只有 ${issue.ratio.toFixed(2)}:1，要求 ≥ ${issue.min}:1（差 ${issue.shortfall.toFixed(2)}）`,
      )
    } else {
      lines.push(`${issue.path === '' ? '文件' : issue.path}：${issue.message}`)
    }
  }
  return lines
}

// ─── 内置主题：tokens.css 读成同一形状 ────────────────────────

export interface ParsedTokens {
  colors: Partial<Record<ColorRole, string>>
  shadows?: ThemeShadows
}

function parseTokenBlock(body: string): ParsedTokens {
  const colors: Partial<Record<ColorRole, string>> = {}
  const shadows: ThemeShadows = {}
  for (const declaration of body.split(';')) {
    const colon = declaration.indexOf(':')
    if (colon < 0) continue
    const name = declaration.slice(0, colon).trim()
    if (!name.startsWith('--')) continue
    const value = declaration
      .slice(colon + 1)
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .trim()
    const key = name.slice(2)
    if ((COLOR_ROLES as readonly string[]).includes(key)) colors[key as ColorRole] = value
    else if (key === 'shadow-sm') shadows.sm = value
    else if (key === 'shadow-md') shadows.md = value
  }
  const parsed: ParsedTokens = { colors }
  if (shadows.sm !== undefined || shadows.md !== undefined) parsed.shadows = shadows
  return parsed
}

/** 把 tokens.css 的 :root 与 :root[data-mode="dark"] 两块读成 { light, dark } 的 tokens 形状 */
export function parseTokensCss(css: string): Record<Mode, ParsedTokens> {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, '')
  const lightMatch = /:root\s*\{([^}]*)\}/.exec(stripped)
  const darkMatch = /:root\[data-mode=['"]?dark['"]?\]\s*\{([^}]*)\}/.exec(stripped)
  return {
    light: parseTokenBlock(lightMatch?.[1] ?? ''),
    dark: parseTokenBlock(darkMatch?.[1] ?? ''),
  }
}

/** 内置主题某个模式的 background 颜色串（主进程拿它定 BrowserWindow.backgroundColor） */
export function builtinBackground(css: string, mode: Mode): string {
  const value = parseTokensCss(css)[mode].colors.background
  if (value === undefined || value === '') throw new Error(`tokens.css 的 ${mode} 半边缺少 --background`)
  return value
}

/** 模式偏好落到实际亮暗：system 按系统当前配色 */
export function resolveMode(mode: ThemeMode, systemIsDark: boolean): Mode {
  if (mode === 'system') return systemIsDark ? 'dark' : 'light'
  return mode
}

/** 校验一份设置（来自 IPC 的不可信输入）；合法返回规范形状，否则 null */
export function readThemeSetting(value: unknown): ThemeSetting | null {
  if (!isRecord(value)) return null
  // 第一期只装了内置 wem：白名单之外的 id 不收
  if (value.id !== BUILTIN_THEME_ID) return null
  const mode = THEME_MODES.find((candidate) => candidate === value.mode)
  if (mode === undefined) return null
  return { id: value.id, mode }
}

/** 读配置时用：坏数据回内置默认，不让主题设置拦住启动 */
export function normalizeThemeSetting(value: unknown): ThemeSetting {
  return readThemeSetting(value) ?? { id: BUILTIN_THEME_ID, mode: 'system' }
}