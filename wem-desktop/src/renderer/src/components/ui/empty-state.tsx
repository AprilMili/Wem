import type { ComponentType, ReactNode } from 'react'
import { cn } from '@/lib/cn'

/**
 * 空状态：图标（16px muted）贴着一句话，下面一句补充 + 一个主按钮，在容器里垂直居中。
 * 不垫灰底图标方块；文案说清「这里会有什么」或「下一步做什么」，按钮只放一个。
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
      <div className="flex items-center justify-center gap-1.5">
        <Icon className="size-4 shrink-0 text-muted-foreground" />
        <p className="text-sm text-foreground">{title}</p>
      </div>
      {hint !== undefined && <p className="max-w-72 text-xs leading-relaxed text-muted-foreground">{hint}</p>}
      {action !== undefined && <div className="pt-2">{action}</div>}
    </div>
  )
}