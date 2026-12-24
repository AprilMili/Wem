/**
 * 文档树的数据整形（纯函数）：documents.list 的文档 + 文件夹清单合出一棵树。
 * 文件夹可能空着（存在磁盘上、没文档），也算树节点；祖先目录缺了自动补齐。
 */

import type { DocumentSummary } from '@/api/generated/DocumentSummary'

export interface FolderNode {
  /** 相对工作空间根的路径，斜杠分隔（与后端同口径） */
  path: string
  /** 最后一段名字，树里显示它 */
  name: string
  /** 直接放在这个文件夹里的文档（保持清单顺序） */
  docs: DocumentSummary[]
  /** 直接子文件夹（按路径排） */
  children: FolderNode[]
}

export interface KnowledgeTree {
  rootDocs: DocumentSummary[]
  /** 根下的文件夹（按路径排） */
  folders: FolderNode[]
  /** 全部文件夹路径（含空、含嵌套），排好序 */
  folderPaths: string[]
}

/** 文件夹路径归一：反斜杠改斜杠、去首尾与重复分隔符 */
export function normalizeFolderPath(path: string): string {
  return path
    .replace(/\\/g, '/')
    .split('/')
    .filter((segment) => segment !== '' && segment !== '.')
    .join('/')
}

function ancestors(path: string): string[] {
  const parts = path.split('/').filter((part) => part !== '')
  return parts.map((_, index) => parts.slice(0, index + 1).join('/'))
}

export function buildKnowledgeTree(
  docs: readonly DocumentSummary[],
  folderPaths: readonly string[],
): KnowledgeTree {
  const paths = new Set<string>()
  for (const raw of folderPaths) {
    const path = normalizeFolderPath(raw)
    if (path === '') continue
    for (const ancestor of ancestors(path)) paths.add(ancestor)
  }
  for (const doc of docs) {
    const folder = normalizeFolderPath(doc.folder)
    if (folder === '') continue
    for (const ancestor of ancestors(folder)) paths.add(ancestor)
  }

  const nodes = new Map<string, FolderNode>()
  for (const path of [...paths].sort((a, b) => a.localeCompare(b))) {
    nodes.set(path, {
      path,
      name: path.split('/').pop() ?? path,
      docs: [],
      children: [],
    })
  }

  const rootDocs: DocumentSummary[] = []
  for (const doc of docs) {
    const folder = normalizeFolderPath(doc.folder)
    if (folder === '') {
      rootDocs.push(doc)
      continue
    }
    nodes.get(folder)?.docs.push(doc)
  }

  const folders: FolderNode[] = []
  for (const path of [...nodes.keys()].sort((a, b) => a.localeCompare(b))) {
    const node = nodes.get(path)
    if (node === undefined) continue
    const slash = path.lastIndexOf('/')
    if (slash === -1) {
      folders.push(node)
      continue
    }
    nodes.get(path.slice(0, slash))?.children.push(node)
  }

  return { rootDocs, folders, folderPaths: [...nodes.keys()].sort((a, b) => a.localeCompare(b)) }
}

/** 文件夹空着（没有任何直接文档、也没有子文件夹）才删得掉——目录非空 daemon 会拒绝 */
export function folderIsEmpty(node: FolderNode): boolean {
  return node.docs.length === 0 && node.children.length === 0
}

/** 删不掉时的原因；空文件夹返回 null */
export function folderDeleteBlockReason(node: FolderNode): string | null {
  if (folderIsEmpty(node)) return null
  return '文件夹里还有内容（文档或子文件夹），只能删空文件夹'
}
