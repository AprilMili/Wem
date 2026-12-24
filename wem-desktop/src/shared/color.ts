/**
 * 颜色换算：CSS 颜色串 → sRGB，再按 WCAG 相对亮度算对比度。
 *
 * 主题校验、主进程首屏底色与 e2e/ui-audit.ts 用同一套换算：oklch 先换到线性 sRGB，
 * 再编码成 0–255 的 sRGB；亮度按 WCAG 1.4.3 的公式，对比度是 (亮 + 0.05) / (暗 + 0.05)。
 * 这几个函数互相引用、不依赖模块状态，ui-audit 用它们的源码注入页面，所以每个函数保持自足。
 */

export interface Rgba {
  r: number
  g: number
  b: number
  a: number
}

/** 解析 #rgb / #rgba / #rrggbb / #rrggbbaa / rgb() / rgba() / oklch() / color(srgb …)；认不出返回 null */
export function parseColor(css: string): Rgba | null {
  const text = css.trim().toLowerCase()
  if (text === '' || text === 'transparent' || text === 'none') return null
  if (text.startsWith('#')) {
    const hex = text.slice(1)
    if (!/^[0-9a-f]+$/.test(hex)) return null
    const full =
      hex.length === 3 || hex.length === 4
        ? hex
            .split('')
            .map((part) => part + part)
            .join('')
        : hex
    if (full.length !== 6 && full.length !== 8) return null
    return {
      r: Number.parseInt(full.slice(0, 2), 16),
      g: Number.parseInt(full.slice(2, 4), 16),
      b: Number.parseInt(full.slice(4, 6), 16),
      a: full.length === 8 ? Number.parseInt(full.slice(6, 8), 16) / 255 : 1,
    }
  }
  const open = text.indexOf('(')
  if (open < 0 || !text.endsWith(')')) return null
  const fn = text.slice(0, open).trim()
  const tokens = text.slice(open + 1, -1).match(/-?[\d.]+%?/g) ?? []
  const number = (token: string | undefined): number => {
    if (token === undefined) return 0
    return token.endsWith('%') ? Number(token.slice(0, -1)) / 100 : Number(token)
  }
  const alpha = tokens.length > 3 ? number(tokens[3]) : 1
  if (fn === 'rgb' || fn === 'rgba') {
    const channel = (token: string | undefined): number =>
      token !== undefined && token.endsWith('%') ? number(token) * 255 : number(token)
    return { r: channel(tokens[0]), g: channel(tokens[1]), b: channel(tokens[2]), a: alpha }
  }
  if (fn === 'oklch') return oklchToRgba(number(tokens[0]), number(tokens[1]), number(tokens[2]), alpha)
  if (fn === 'color') {
    const channel = (token: string | undefined): number => Math.max(0, Math.min(1, number(token))) * 255
    return { r: channel(tokens[0]), g: channel(tokens[1]), b: channel(tokens[2]), a: alpha }
  }
  return null
}

export function oklchToRgba(l: number, c: number, h: number, alpha: number): Rgba {
  const rad = (h * Math.PI) / 180
  const a = c * Math.cos(rad)
  const b = c * Math.sin(rad)
  const l1 = l + 0.3963377774 * a + 0.2158037573 * b
  const m1 = l - 0.1055613458 * a - 0.0638541728 * b
  const s1 = l - 0.0894841775 * a - 1.291485548 * b
  const [l3, m3, s3] = [l1 ** 3, m1 ** 3, s1 ** 3]
  const encode = (linear: number): number => {
    const value = Math.max(0, Math.min(1, linear))
    return (value <= 0.0031308 ? 12.92 * value : 1.055 * value ** (1 / 2.4) - 0.055) * 255
  }
  return {
    r: encode(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
    g: encode(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
    b: encode(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
    a: alpha,
  }
}

export function luminance(color: Rgba): number {
  const linear = (channel: number): number => {
    const value = channel / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/** WCAG 对比度：亮的那份在上面 */
export function contrastRatio(one: Rgba, other: Rgba): number {
  const [hi, lo] = [luminance(one), luminance(other)].sort((a, b) => b - a) as [number, number]
  return (hi + 0.05) / (lo + 0.05)
}

/** 半透明的前景色叠在不透明的底色上，得到实际画出来的颜色 */
export function over(top: Rgba, base: Rgba): Rgba {
  return {
    r: top.r * top.a + base.r * (1 - top.a),
    g: top.g * top.a + base.g * (1 - top.a),
    b: top.b * top.a + base.b * (1 - top.a),
    a: 1,
  }
}

/** #rrggbb；透明通道丢掉（调用方已经决定叠在什么底色上） */
export function toHex(color: Rgba): string {
  return (
    '#' +
    [color.r, color.g, color.b]
      .map((value) => Math.round(Math.max(0, Math.min(255, value))).toString(16).padStart(2, '0'))
      .join('')
  )
}