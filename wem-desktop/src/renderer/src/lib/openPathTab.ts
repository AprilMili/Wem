/**
 * 点一个磁盘路径 → 该开哪个标签
 *
 * `.wemd` 是笔记：先按命名规则在知识库里找那篇文档，对上就开文档标签（编辑器），
 * 对不上就退化成代码预览（显示原始内容，预览里会注明）。其余路径一律开代码预览：
 * 不认识的扩展名没有高亮也不要紧。二进制、超大文件由预览读了内容自己判（只读 + 一句说明
 * +「用系统应用打开」的按钮），交不交给系统由用户点。
 */

import { fileKind } from '@/api/fileKind'
import { listDocuments } from '@/api/knowledge'
import { wemdFileName } from '@/api/wemdPath'
import { useWindowStore } from '@/layout/windowStore'
import { fileBaseName, relativeSegments } from '@/lib/paths'
import { useWorkspaceStore } from '@/stores/workspaceStore'

/**
 * 这个 .wemd 文件对应知识库里的哪一篇：磁盘上的相对路径（相对工作空间根）对上「所在文件夹 + 标题转的文件名」。
 * 对不上返回 null（不猜）。根目录还不知道（知识库没开）也是 null。
 */
async function matchDocumentId(path: string, workspace: string, root: string | null): Promise<string | null> {
  const segments = root === null ? null : relativeSegments(root, path)
  if (segments === null) return null
  const documents = await listDocuments(workspace).catch((error: unknown) => {
    console.warn('[file] 列文档失败，.wemd 按原始内容打开：', error)
    return []
  })
  const relative = segments.join('/')
  const target = relative.toLowerCase()
  for (const summary of documents) {
    const folder = summary.folder === '' ? '' : `${summary.folder.replace(/\\/g, '/')}/`
    if (`${folder}${wemdFileName(summary.title)}`.toLowerCase() === target) return summary.doc_id
  }
  return null
}

/** 点一个文件：句柄与根目录都从 workspaceStore 取（文件树手里只有路径） */
export async function openPathAsTab(path: string): Promise<void> {
  const { openTab } = useWindowStore.getState()
  const { current: workspace, root } = useWorkspaceStore.getState()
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
      return
    }
  }

  openTab({ id: path, kind: 'code', title: name, filePath: path })
}
