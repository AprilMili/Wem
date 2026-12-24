/**
 * 文档树里文件夹的折叠状态：按知识库的根分表记在模块级的表里，切视图 / 刷新回来还在
 * （与文件树的展开表、workspaceKnowledgeFold 同一做法）。表里存「折起来的」文件夹路径：
 * 没记过的默认展开。
 */

const collapsedFolders = new Map<string, Set<string>>()

function foldersOf(root: string): Set<string> {
  let set = collapsedFolders.get(root)
  if (set === undefined) {
    set = new Set()
    collapsedFolders.set(root, set)
  }
  return set
}

export function isFolderCollapsed(root: string, path: string): boolean {
  return collapsedFolders.get(root)?.has(path) === true
}

export function setFolderCollapsed(root: string, path: string, collapsed: boolean): void {
  if (collapsed) foldersOf(root).add(path)
  else collapsedFolders.get(root)?.delete(path)
}
