/**
 * 思考档位（会话级单旋钮）：档位集合、下拉选项与发回 daemon 的字段形状
 */

import type { ThinkingLevelConfig } from '@/api/generated/ThinkingLevelConfig'

/** 'default' = 不设会话档，由后端按 模型 > 端点 > 全局 合流；其余就是线上各档 */
export type ThinkingLevel = 'default' | ThinkingLevelConfig

/**
 * 档位标签，声明顺序就是下拉里的顺序（默认档在最前）。
 * 用 Record 盯住枚举：协议加一档而这里没跟上，编译就红。
 */
const THINKING_LABELS: Record<ThinkingLevel, string> = {
  default: '默认',
  off: '关闭',
  low: '低',
  medium: '中',
  high: '高',
}

export const THINKING_OPTIONS: ReadonlyArray<{ value: ThinkingLevel; label: string }> = (
  Object.keys(THINKING_LABELS) as ThinkingLevel[]
).map((value) => ({ value, label: THINKING_LABELS[value] }))

/** 档位 → RPC thinking 字段（'default' → null = 跟随下层） */
export function thinkingToRpc(t: ThinkingLevel): ThinkingLevelConfig | null {
  return t === 'default' ? null : t
}