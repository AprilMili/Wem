/**
 * 树的排序：文件夹在前，同一类里按自然序（file2 在 file10 前），忽略大小写。
 *
 * 文件树与文档树共用这一份比较函数：同一堆名字在两棵树里顺序一致。
 * 自然序走 Intl.Collator 的 numeric，不自己切数字段；忽略大小写用 sensitivity: 'base'，
 * 两个名字仅差大小写时再按原样大小写破平，保证结果稳定。
 */

const natural = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

export interface TreeOrderEntry {
  name: string
  isFolder: boolean
}

export function compareTreeNames(a: string, b: string): number {
  const primary = natural.compare(a, b)
  if (primary !== 0) return primary
  return a < b ? -1 : a > b ? 1 : 0
}

export function compareTreeEntries(a: TreeOrderEntry, b: TreeOrderEntry): number {
  if (a.isFolder !== b.isFolder) return a.isFolder ? -1 : 1
  return compareTreeNames(a.name, b.name)
}

export function sortedTreeEntries<T extends TreeOrderEntry>(entries: readonly T[]): T[] {
  return [...entries].sort(compareTreeEntries)
}