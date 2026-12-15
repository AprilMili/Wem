import { cn } from '@/lib/utils'

/**
 * 加载态的骨架：一块灰面加一道微光，比转圈安静，也更像「内容马上就来」。
 * 几块叠起来就是一列：`<Skeleton className="h-4 w-40" /> <Skeleton className="h-4 w-64" />`。
 */
export function Skeleton({ className }: { className?: string }) {
  return (
    <div
      aria-hidden="true"
      className={cn(
        'relative overflow-hidden rounded-sm bg-muted',
        // 微光：一道 2 倍宽的亮带从左往右扫，1.6 秒一轮
        "after:absolute after:inset-0 after:-translate-x-full after:animate-[shimmer_1.6s_infinite] after:bg-gradient-to-r after:from-transparent after:via-foreground/[0.04] after:to-transparent",
        className,
      )}
    />
  )
}

/** 列表加载时的几行骨架：行数按需要给，默认 3 行 */
export function SkeletonList({ rows = 3, className }: { rows?: number; className?: string }) {
  return (
    <div className={cn('flex flex-col gap-2 p-2', className)} aria-busy="true" aria-live="polite">
      {Array.from({ length: rows }, (_, index) => (
        <Skeleton key={index} className="h-6" />
      ))}
    </div>
  )
}