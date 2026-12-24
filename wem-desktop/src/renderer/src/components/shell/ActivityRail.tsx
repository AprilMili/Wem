/**
 * ActivityRail — 活动栏那条轨：顶部「我在哪」（可选）、一列视图按钮、底部（可选）
 *
 * 左右各一个实例（ActivityBar 放上下文与侧边栏视图，RightActivityBar 放跟着内容走的参考视图）。
 * 轨是固定 48px 的图标列，只放图标不显示文字：宽度是视觉定死的，不进布局文档；**不在轨的右缘放拖柄**
 * ——左侧栏的宽度由 Sidebar 右缘那条整高拖柄调，两个 4px 拖柄挨着只会互相抢。
 * hover 是背景 120ms 渐变 + 图标跟着变色，没有位移。
 */

import type { ComponentType, ReactNode } from 'react'
import { Button } from '@/components/ui/button'

/** 轨宽：32px 图标钮 + 两侧各 8px 内边距（4 的倍数），图标列只放得下图标 */
const RAIL_WIDTH_PX = 48

export interface RailItem {
  id: string
  label: string
  /** 补在提示里的一句（如收着时的「展开侧边栏」），没有就不写 */
  hint?: string
  icon: ComponentType<{ className?: string }>
  lit: boolean
  onClick(): void
}

/** 轨上每一个按钮的样子：高亮是背景。轨顶的切换器与视图按钮共用这一份 */
export function railButtonClasses(lit: boolean): string {
  return `h-8 w-full justify-center text-xs font-normal ${
    lit ? 'bg-accent text-foreground' : 'text-muted-foreground'
  }`
}

export function ActivityRail({
  items,
  header,
  footer,
}: {
  items: RailItem[]
  /** 轨顶那一截（功能区切换器之类的入口）；没有就不画，也不画它底下那道分隔线 */
  header?: ReactNode
  /** 轨底的那一截（左轨放设置） */
  footer?: ReactNode
}) {
  return (
    <div className="relative flex shrink-0 flex-col gap-1 bg-surface py-2" style={{ width: RAIL_WIDTH_PX }}>
      {header !== undefined && (
        <>
          <div className="px-2">{header}</div>
          {/* 上一截与下面一组之间只留间距：两截都是轨底色，靠留白分段，不描线 */}
          <div className="h-1" />
        </>
      )}
      {items.map((item) => (
        <div key={item.id} className="px-2">
          <RailButton item={item} />
        </div>
      ))}
      {footer !== undefined && <div className="mt-auto px-2">{footer}</div>}
    </div>
  )
}

export function RailButton({ item }: { item: RailItem }) {
  const Icon = item.icon
  return (
    <Button
      variant="ghost"
      title={item.hint === undefined ? item.label : `${item.label}（${item.hint}）`}
      aria-label={item.hint === undefined ? item.label : `${item.label}（${item.hint}）`}
      aria-current={item.lit ? 'page' : undefined}
      onClick={item.onClick}
      className={railButtonClasses(item.lit)}
    >
      <Icon className="h-4 w-4 shrink-0 transition-colors" />
    </Button>
  )
}
