/**
 * 文件树的隐藏规则：知识库根文件夹被提升到左侧工作台的知识库区块，文件树里不再重复列它。
 *
 * 知识库根连文件夹带里面的内容（.wemd、资源、子目录）一起隐；嵌套的知识库也按根路径逐个命中。
 * 工作台根自身不算知识库，不会出现在 roots 里。
 */

import { isWithin, sameFolder } from '../../lib/paths.ts'

interface NamedEntry {
  path: string
  name: string
}

function isHiddenByKnowledge(
  entry: NamedEntry,
  roots: readonly string[],
): boolean {
  return roots.some((root) => sameFolder(entry.path, root) || isWithin(root, entry.path))
}

/** 列某个文件夹时留下能出现在文件树里的条目：知识库根与它里面的内容不重复列 */
export function visibleFileEntries<T extends NamedEntry>(
  entries: readonly T[],
  roots: readonly string[],
): T[] {
  if (roots.length === 0) return [...entries]
  return entries.filter((entry) => !isHiddenByKnowledge(entry, roots))
}