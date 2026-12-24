import * as React from 'react'

import { cn } from '@/lib/cn'

/** shadcn/ui Input（标准版） */
function Input({ className, type, ...props }: React.ComponentProps<'input'>) {
  return (
    <input
      type={type}
      data-slot="input"
      className={cn(
        'flex h-8 w-full min-w-0 rounded-sm border border-border bg-transparent px-3 py-1 text-sm transition outline-none',
        'file:inline-flex file:h-7 file:border-0 file:bg-transparent file:text-sm file:font-medium',
        'placeholder:text-subtle-foreground',
        'focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25',
        'disabled:cursor-not-allowed disabled:opacity-50',
        'selection:bg-selection',
        className,
      )}
      {...props}
    />
  )
}

export { Input }
