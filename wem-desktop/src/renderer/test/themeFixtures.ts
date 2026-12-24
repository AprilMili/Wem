/**
 * 主题单测的共用料：从 tokens.css 读出生效的内置 wem 文档（校验器与界面里 wem 同一个解析入口）。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { COLOR_ROLES, parseTokensCss, type ColorRole, type ThemeDocument } from '../../shared/themeDocument.ts'

export function builtinTokensCss(): string {
  return readFileSync(fileURLToPath(new URL('../src/tokens.css', import.meta.url)), 'utf8')
}

export function builtinDocument(): ThemeDocument {
  const parsed = parseTokensCss(builtinTokensCss())
  const half = (mode: 'light' | 'dark'): ThemeDocument['tokens']['light'] => ({
    colors: Object.fromEntries(COLOR_ROLES.map((role) => [role, parsed[mode].colors[role] ?? ''])) as Record<
      ColorRole,
      string
    >,
    ...(parsed[mode].shadows === undefined ? {} : { shadows: parsed[mode].shadows }),
  })
  return {
    format: 1,
    id: 'wem',
    name: 'Wem 标准',
    author: 'Wem',
    version: '1.0.0',
    tokens: { light: half('light'), dark: half('dark') },
  }
}