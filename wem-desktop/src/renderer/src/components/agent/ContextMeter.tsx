/**
 * ContextMeter — 上下文用量条（每次模型调用后 Usage 事件刷新）
 *
 * 阈值对齐自动压缩策略的节奏：临近压缩变黄，超过即红。
 */

import { Gauge } from 'lucide-react'

export function ContextMeter({ used, max }: { used: number; max: number }) {
  const pct = Math.min(100, Math.round((used / max) * 100))
  const fmt = (n: number) => n.toLocaleString()
  const barColor = pct >= 90 ? 'bg-red-500' : pct >= 70 ? 'bg-amber-500' : 'bg-emerald-500'
  return (
    <div
      className="ml-auto flex items-center gap-2"
      title={`上下文 ${fmt(used)} / ${fmt(max)} tokens（自动压缩阈值内）`}
    >
      <Gauge className="h-3 w-3 text-muted-foreground" />
      <span className="text-xs text-muted-foreground tabular-nums">{pct}%</span>
      <div className="w-12 h-1 rounded-full bg-muted overflow-hidden">
        <div className={`h-full rounded-full transition-all ${barColor}`} style={{ width: `${pct}%` }} />
      </div>
    </div>
  )
}