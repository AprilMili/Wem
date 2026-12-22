/**
 * 装配自检发现的档位词（与 TUI 的 /status 同一套）
 */

import type { ReadinessLevelView } from './generated/ReadinessLevelView'

export function readinessLabel(level: ReadinessLevelView): string {
  switch (level) {
    case 'error':
      return '[错误]'
    case 'warning':
      return '[警告]'
    default: {
      // 档位表新增一档而这里没跟上：编译期报错；运行期如实写下陌生档位
      const unknown: never = level
      return `[${String(unknown)}]`
    }
  }
}