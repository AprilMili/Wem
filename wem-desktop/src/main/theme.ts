/**
 * 主进程侧的主题：建窗口前按本地配置算 BrowserWindow.backgroundColor。
 *
 * 底色取自 tokens.css 的 --background（构建期 ?raw 内联，与渲染端同一份数值）：
 * 窗口 show:false 到 ready-to-show，第一帧露出前底色就已经是当前主题的颜色。
 */

import tokensCss from '../renderer/src/tokens.css?raw'
import { parseColor, toHex } from '../shared/color'
import { builtinBackground, resolveMode, type ThemeSetting } from '../shared/themeDocument'

export function windowBackground(setting: ThemeSetting, systemIsDark: boolean): string {
  const mode = resolveMode(setting.mode, systemIsDark)
  const color = parseColor(builtinBackground(tokensCss, mode))
  // tokens.css 是仓里的文件，background 跑过内置主题单测；认不出只可能是它被改坏了，宁可起不来也不白闪
  if (color === null) throw new Error(`tokens.css 的 ${mode} --background 不是可识别的颜色`)
  return toHex(color)
}