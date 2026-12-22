/**
 * 装配自检发现的显示文本：档位词（与 TUI 的 /status 同一套）+ 原因
 */

import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'
import type { ReadinessLevelView } from '@/api/generated/ReadinessLevelView'

function readinessLevelLabel(level: ReadinessLevelView): string {
  switch (level) {
    case 'error':
      return '[错误]'
    case 'warning':
      return '[警告]'
    default: {
      // 档位表新增一档而这里没跟上：编译期报错；运行期如实写下陌生档位，不冒充已知两档
      const unknown: never = level
      return `[${String(unknown)}]`
    }
  }
}

/** 一条自检发现的显示文本：档位词 + 原因 */
export function readinessLine(finding: ReadinessFindingView): string {
  return `${readinessLevelLabel(finding.level)} ${finding.message}`
}