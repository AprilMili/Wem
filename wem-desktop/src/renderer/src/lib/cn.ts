/**
 * 合并条件 class 名并交给 tailwind-merge 收掉冲突的原子类（shadcn 组件的 cn）。
 */

import { clsx, type ClassValue } from "clsx"
import { twMerge } from "tailwind-merge"

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}