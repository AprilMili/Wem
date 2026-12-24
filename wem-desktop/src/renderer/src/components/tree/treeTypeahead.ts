/**
 * 树的类型查找（键盘敲字母跳项）：按名字前缀匹配、忽略大小写，从当前项往后找，绕回开头。
 *
 * 查到当前项就算命中（继续敲第二个字母时停在原项，不跳到下一个同前缀）；
 * 单个字母仍从下一项找起，这样同一个字母连敲会轮着走。找不到返回 -1，由调用方保持原选择。
 */

export const TYPEAHEAD_RESET_MS = 1000

export function typeaheadTarget(names: readonly string[], currentIndex: number, query: string): number {
  const q = query.trim().toLowerCase()
  const count = names.length
  if (q === '' || count === 0) return -1
  const normalized = names.map((name) => name.toLowerCase())
  const current = currentIndex >= 0 && currentIndex < count ? currentIndex : -1
  if (query.length > 1 && current >= 0 && normalized[current]?.startsWith(q) === true) return current
  for (let step = 1; step <= count; step++) {
    const index = (((current + step) % count) + count) % count
    if (normalized[index]?.startsWith(q) === true) return index
  }
  return -1
}