/**
 * 点一个磁盘路径 → 该开哪个标签
 *
 * `.wemd` 是笔记：按相对路径在知识库里找那篇文档，对上就开文档标签（编辑器），
 * 对不上就退化成代码预览（显示原始内容，预览里会注明）。其余文本路径一律开代码预览：
 * 不认识的扩展名没有高亮也不要紧。二进制按扩展名在打开之前就拦下，不开标签（打不开就说打不开，
 * 不交给别的程序）；超大文件由预览读了内容自己判，只读 + 一句说明。
 */

import { fileKind, isBinaryPath } from '@/api/fileKind'
import { listDocuments } from '@/api/knowledge'
import { useWindowStore } from '@/layout/windowStore'
import { fileBaseName, relativeSegments } from '@/lib/paths'
import { useWorkspaceStore } from '@/stores/workspaceStore'

/**
 * 这个 .wemd 文件对应知识库里的哪一篇：磁盘上的相对路径（相对工作空间根）对上清单里那一篇的 path。
 * 路径是 daemon 按索引给的，界面不拿标题反推文件名——那条规则只在 wem-knowledge 的 naming.rs 一处。
 * 对不上返回 null（不猜）。根目录还不知道（知识库没开）也是 null。
 */
async function matchDocumentId(path: string, workspace: string, root: string | null): Promise<string | null> {
  const segments = root === null ? null : relativeSegments(root, path)
  if (segments === null) return null
  const documents = await listDocuments(workspace).catch((error: unknown) => {
    console.warn('[file] 列文档失败，.wemd 按原始内容打开：', error)
    return []
  })
  const target = segments.join('/').toLowerCase()
  for (const summary of documents) {
    if (summary.path.toLowerCase() === target) return summary.doc_id
  }
  return null
}

/** 点一个文件：句柄与根目录都从 workspaceStore 取（文件树手里只有路径） */
/** 返回 false = 没开（二进制）；文件树据此给一句说明 */
export async function openPathAsTab(path: string): Promise<boolean> {
  const { openTab } = useWindowStore.getState()
  const { current: workspace, root } = useWorkspaceStore.getState()
  if (isBinaryPath(path)) return false
  const name = fileBaseName(path)
  const kind = fileKind(path)

  if (kind === 'note' && workspace !== null) {
    const docId = await matchDocumentId(path, workspace, root)
    if (docId !== null) {
      openTab({
        id: docId,
        kind: 'note',
        title: name.replace(/\.wemd$/i, ''),
        documentId: docId,
      })
      return true
    }
  }

  openTab({ id: path, kind: 'code', title: name, filePath: path })
  return true
}
