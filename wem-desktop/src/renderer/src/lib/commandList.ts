/**
 * 命令面板的列表算法（纯函数，node --test 直接跑）
 *
 * 上下键在空列表或过滤后变短的列表里也不能把下标走到界外：越界之后回车没反应、
 * 高亮整行消失，看起来像键盘坏了。
 */

/** 当前高亮项：夹在 [0, count-1]；空列表回 0 */
export function clampSelection(index: number, count: number): number {
  if (count <= 0) return 0
  return Math.min(Math.max(index, 0), count - 1)
}

/** 上下移动一格：到头就不动，空列表停在 0 */
export function stepSelection(index: number, delta: number, count: number): number {
  return clampSelection(index + delta, count)
}

/** 按标签过滤（大小写不敏感；空查询原样返回） */
export function filterByLabel<T extends { label: string }>(items: T[], query: string): T[] {
  const needle = query.trim().toLowerCase()
  if (needle === '') return items
  return items.filter((item) => item.label.toLowerCase().includes(needle))
}