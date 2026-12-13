/**
 * 点一个磁盘路径 → 该开哪个标签
 *
 * `.wemd` 是笔记：先按命名规则在知识库里找那篇文档，对上就开文档标签（编辑器），
 * 对不上就退化成代码预览（显示原始内容，预览里会注明）；代码类开代码预览；其余
 * 交给系统默认应用（预览器插件接进来后会插在这条兜底之前）。
 */

import { fileBaseName, fileKind } from '@/api/fileKind'
import { openExternally } from '@/api/fs'
import { listDocuments } from '@/api/knowledge'
import { wemdFileName } from '@/api/wemdPath'
import { useRegionStore } from '@/layout/regionStore'

/** 相对工作空间的路径（两边都换成 / 再比）；不在工作空间里返回 null */
function relativeToWorkspace(path: string, workspace: string): string | null {
  const normalizedPath = path.replace(/\\/g, '/')
  const normalizedWorkspace = workspace.replace(/\\/g, '/').replace(/\/+$/, '')
  if (normalizedPath === normalizedWorkspace) return ''
  const prefix = `${normalizedWorkspace}/`
  return normalizedPath.startsWith(prefix) ? normalizedPath.slice(prefix.length) : null
}

/** 这个 .wemd 文件对应知识库里的哪一篇；对不上返回 null（不猜） */
async function matchDocumentId(path: string, workspace: string): Promise<string | null> {
  const relative = relativeToWorkspace(path, workspace)
  if (relative === null) return null
  const documents = await listDocuments(workspace).catch((error: unknown) => {
    console.warn('[file] 列文档失败，.wemd 按原始内容打开：', error)
    return []
  })
  const target = relative.toLowerCase()
  for (const summary of documents) {
    const folder = summary.folder === '' ? '' : `${summary.folder.replace(/\\/g, '/')}/`
    if (`${folder}${wemdFileName(summary.title)}`.toLowerCase() === target) return summary.doc_id
  }
  return null
}

export async function openPathAsTab(path: string, workspace: string | null): Promise<void> {
  const { openTab } = useRegionStore.getState()
  const name = fileBaseName(path)
  const kind = fileKind(path)

  if (kind === 'note' && workspace !== null) {
    const docId = await matchDocumentId(path, workspace)
    if (docId !== null) {
      openTab({
        id: docId,
        kind: 'note',
        title: name.replace(/\.wemd$/i, ''),
        documentId: docId,
        workspace,
      })
      return
    }
  }

  if (kind === 'external') {
    await openExternally(path).catch((error: unknown) => {
      console.warn('[file] 交给系统默认应用失败：', error)
    })
    return
  }

  openTab({ id: path, kind: 'code', title: name, filePath: path })
}
