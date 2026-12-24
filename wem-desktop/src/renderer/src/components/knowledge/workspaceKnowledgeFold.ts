/**
 * 左侧工作台区块里每个知识库入口的展开状态：记在模块级的表里，切视图 / 刷新回来还在（与文件树的展开表同一做法）。
 * 表里存「折起来的」根：没记过的默认展开。
 */

const collapsedRoots = new Set<string>()

export function isKnowledgeCollapsed(root: string): boolean {
  return collapsedRoots.has(root)
}

export function setKnowledgeCollapsed(root: string, collapsed: boolean): void {
  if (collapsed) collapsedRoots.add(root)
  else collapsedRoots.delete(root)
}