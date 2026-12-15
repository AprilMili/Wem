import type { ComponentType, ReactNode } from 'react'
import { cn } from '@/lib/utils'

/**
 * 空状态：32px 的图标（muted）+ 一句话（13px）+ 一个主按钮，在容器里垂直居中。
 * 文案说清「这里会有什么」或「下一步做什么」，按钮只放一个。
 */
export function EmptyState({
  icon: Icon,
  title,
  hint,
  action,
  className,
}: {
  icon: ComponentType<{ className?: string }>
  title: string
  /** 补充一句：为什么空、或怎么才有。没有就不写 */
  hint?: string
  action?: ReactNode
  className?: string
}) {
  return (
    <div className={cn('flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center', className)}>
      <div className="flex h-12 w-12 items-center justify-center rounded-lg bg-muted">
        <Icon className="h-8 w-8 text-muted-foreground/70" />
      </div>
      <p className="text-sm text-foreground">{title}</p>
      {hint !== undefined && <p className="max-w-[280px] text-xs leading-relaxed text-muted-foreground">{hint}</p>}
      {action !== undefined && <div className="pt-2">{action}</div>}
    </div>
  )
}