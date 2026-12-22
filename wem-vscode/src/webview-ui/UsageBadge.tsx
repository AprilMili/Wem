/**
 * UsageBadge — 底栏用量显示：上下文占用百分比（悬停看 provider 缓存明细）+ 后台压缩标记
 */

import type { ChatUsage } from './chatState'
import type { CompactStatus } from './generated/CompactStatus'

export function UsageBadge({ usage }: { usage: ChatUsage | null }): React.ReactElement | null {
  if (!usage) return null
  const pct = usage.max > 0 ? Math.round((usage.used / usage.max) * 100) : 0
  return (
    <>
      <span className="usage" title={usageTitle(usage)}>
        {pct}%
      </span>
      {compactBadge(usage.compact ?? 'idle')}
    </>
  )
}

/** 悬停说明：上下文占用加 provider 缓存明细。 */
function usageTitle(usage: ChatUsage): string {
  const ratio = usage.max > 0 ? Math.round((usage.used / usage.max) * 100) : 0
  const lines = [`上下文 ${usage.used} / ${usage.max}（${ratio}%）`]
  const report = usage.report
  if (report) {
    lines.push(
      `输入 ${report.input} · 缓存命中 ${report.cached} · 新建缓存 ${report.cacheCreation} · 输出 ${report.output}`,
    )
  }
  return lines.join('\n')
}

/** 后台压缩的轻量标记：只在运行中/待应用时出现，空闲不占位。 */
function compactBadge(compact: CompactStatus): React.ReactElement | null {
  if (compact === 'idle') return null
  return (
    <span className={`compact-badge ${compact}`} title="后台摘要压缩状态">
      {compact === 'running' ? '压缩中' : '待应用'}
    </span>
  )
}