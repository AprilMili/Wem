/**
 * 把主题落到 <html> 上：设 data-theme 与 data-mode，文件主题再把该模式的变量写成内联自定义属性。
 *
 * 内置 wem 的数值在 tokens.css，只挂属性（清掉上一次文件主题留下的内联变量）。
 * 文件主题的变量写在 documentElement 的内联样式上，压过 :root 与 :root[data-mode="dark"]；
 * 切回内置主题时把这批内联属性清掉。亮暗两半走同一入口，深色就是 wem 的 dark 半边。
 */

import { COLOR_ROLES, type Mode, type ThemeDocument } from '../../../shared/themeDocument'

/** 主题能写进 <html> 的全部自定义属性名：切换时按它整批清干净 */
const THEME_VARIABLES: readonly string[] = [
  ...COLOR_ROLES.map((role) => `--${role}`),
  '--shadow-sm',
  '--shadow-md',
  '--radius-sm',
  '--radius-md',
  '--radius-lg',
  '--motion-fast',
  '--motion-slow',
  '--font-sans',
  '--font-mono',
]

/** 一份主题文档在某个模式下要写的自定义属性（applyTheme 与单测共用） */
export function themeVariables(document: ThemeDocument, mode: Mode): Array<[string, string]> {
  const tokens = document.tokens[mode]
  const vars: Array<[string, string]> = COLOR_ROLES.map((role) => [`--${role}`, tokens.colors[role]])
  if (tokens.shadows?.sm !== undefined) vars.push(['--shadow-sm', tokens.shadows.sm])
  if (tokens.shadows?.md !== undefined) vars.push(['--shadow-md', tokens.shadows.md])
  if (document.radius !== undefined) {
    const radius = document.radius
    vars.push(['--radius-sm', `${Math.max(0, radius - 2)}px`])
    vars.push(['--radius-md', `${radius}px`])
    vars.push(['--radius-lg', `${radius}px`])
  }
  if (document.motion?.fastMs !== undefined) vars.push(['--motion-fast', `${document.motion.fastMs}ms`])
  if (document.motion?.slowMs !== undefined) vars.push(['--motion-slow', `${document.motion.slowMs}ms`])
  if (document.fonts?.sans !== undefined) vars.push(['--font-sans', document.fonts.sans])
  if (document.fonts?.mono !== undefined) vars.push(['--font-mono', document.fonts.mono])
  return vars
}

/** 应用主题：内置主题 document 传 null；同步写属性与变量，调用完下一帧就换好 */
export function applyTheme(themeId: string, mode: Mode, document_: ThemeDocument | null): void {
  // store 的单测跑在 node 里，没有 DOM 可写
  if (typeof document === 'undefined') return
  const root = document.documentElement
  for (const name of THEME_VARIABLES) root.style.removeProperty(name)
  root.dataset.theme = themeId
  root.dataset.mode = mode
  if (document_ === null) return
  for (const [name, value] of themeVariables(document_, mode)) root.style.setProperty(name, value)
}