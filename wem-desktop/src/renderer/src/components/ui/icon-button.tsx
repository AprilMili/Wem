/**
 * IconButton — 20×20 的幽灵图标钮：树头、工具条与行内二级动作用它
 *
 * 16px 图标走 Button 的基础 svg 尺寸；hover 出 accent 底，键盘焦点走 ring。
 * 可访问名一律 aria-label（必填），title 写同一条提示，有快捷键就写进提示里。
 */

import type { ComponentProps } from 'react'
import { cn } from '@/lib/cn'
import { Button } from './button'

type IconButtonProps = Omit<ComponentProps<typeof Button>, 'aria-label'> & { 'aria-label': string }

export function IconButton({ className, ...props }: IconButtonProps) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-2xs"
      className={cn('text-muted-foreground', className)}
      {...props}
    />
  )
}