/**
 * ActivityRail — 活动栏那条轨：顶部「我在哪」（可选）、一列视图按钮、底部（可选），靠窗内侧一条分隔条可拖宽
 *
 * 左右各一个实例（ActivityBar 放上下文与侧边栏视图，RightActivityBar 放跟着内容走的参考视图），方向只差
 * 边框与分隔条在哪一侧、拖分隔条时 delta 的符号。宽度由调用方记进布局配置。
 * hover 是背景 120ms 渐变 + 图标跟着变色，没有位移。
 */

import { useState, type ComponentType, type ReactNode } from 'react'
import { ACTIVITY_LABEL_THRESHOLD, ACTIVITY_MAX_WIDTH, ACTIVITY_MIN_WIDTH } from '@/layout/windowModel'
import { useResize } from '@/hooks/useResize'

export interface RailItem {
  id: string
  label: string
  /** 补在提示里的一句（如收着时的「展开侧边栏」），没有就不写 */
  hint?: string
  icon: ComponentType<{ className?: string }>
  lit: boolean
  onClick(): void
}

/** 轨上每一个按钮的样子：高亮是背景，过阈值显示文字。轨顶的切换器与视图按钮共用这一份 */
export function railButtonClasses(lit: boolean, showLabels: boolean): string {
  return `flex h-8 w-full items-center gap-2 rounded-sm px-2 transition-colors cursor-pointer ${
    showLabels ? 'justify-start' : 'justify-center'
  } ${
    lit ? 'bg-accent text-foreground' : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
  }`
}

export function ActivityRail({
  side,
  items,
  header,
  footer,
  width,
  onWidthChange,
}: {
  side: 'left' | 'right'
  items: RailItem[]
  /** 轨顶那一截（左轨放「我在哪」的上下文切换器）；没有就不画，也不画它底下那道分隔线 */
  header?: ReactNode
  /** 轨底的那一截（左轨放设置） */
  footer?: ReactNode
  width: number
  onWidthChange(width: number): void
}) {
  /** 拖动过程中的实时宽度：拖完才交给调用方落盘（不每帧写盘） */
  const [draggingWidth, setDraggingWidth] = useState<number | null>(null)
  const current = draggingWidth ?? width
  const showLabels = current >= ACTIVITY_LABEL_THRESHOLD
  const startResize = useResize({
    direction: 'horizontal',
    getInitial: (event) => event.clientX,
    getSize: () => current,
    // 右轨的分隔条在它左缘：往右拖是变窄
    compute: (start, delta) =>
      Math.min(ACTIVITY_MAX_WIDTH, Math.max(ACTIVITY_MIN_WIDTH, Math.round(side === 'left' ? start + delta : start - delta))),
    onMove: setDraggingWidth,
    onEnd: (next) => {
      setDraggingWidth(null)
      onWidthChange(next)
    },
  })

  return (
    <div
      className={`relative flex shrink-0 flex-col gap-1 bg-surface-2 py-2 ${
        side === 'left' ? 'border-r border-border-subtle' : 'border-l border-border-subtle'
      }`}
      style={{ width: current }}
    >
      {/* 靠窗内侧的分隔条：拖它改宽度，宽度记进布局配置 */}
      <div
        onMouseDown={startResize}
        title="拖动调整宽度"
        className={`absolute inset-y-0 w-1 cursor-col-resize transition-colors hover:bg-primary/40 ${side === 'left' ? 'right-0' : 'left-0'}`}
      />
      {header !== undefined && (
        <>
          <div className="px-2">{header}</div>
          {/* 「我在哪」与「这个上下文的视图」之间一道线：三段各管各的 */}
          <div className="mx-2 border-t border-border-subtle" />
        </>
      )}
      {items.map((item) => (
        <div key={item.id} className="px-2">
          <RailButton item={item} showLabels={showLabels} />
        </div>
      ))}
      {footer !== undefined && <div className="mt-auto px-2">{footer}</div>}
    </div>
  )
}

export function RailButton({ item, showLabels }: { item: RailItem; showLabels: boolean }) {
  const Icon = item.icon
  return (
    <button
      title={item.hint === undefined ? item.label : `${item.label}（${item.hint}）`}
      onClick={item.onClick}
      className={railButtonClasses(item.lit, showLabels)}
    >
      <Icon className="h-4 w-4 shrink-0 transition-colors" />
      {showLabels && <span className="truncate text-xs">{item.label}</span>}
    </button>
  )
}
