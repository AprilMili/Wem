/**
 * 点一个磁盘路径 → 该开哪个标签
 *
 * `.wemd` 是笔记：在打开着的知识库里按相对路径找那篇文档（根包住这个文件的知识库，离得最近的先找），
 * 对上就开知识库里的文档标签（编辑器，标签记着它属于哪个知识库）；哪个知识库都对不上就是一篇
 * 不在知识库里的单文件，开单文件笔记标签（编辑器照常，保存写回原文件，见 WemEditor 的文件模式）。
 * 其余路径一律开文件标签（沿用 kind: 'code'）：文本进 Monaco，图片与 PDF 由 TabContent 按
 * fileKind 分派到图片 / PDF 查看器（字节走 daemon 的 /file 端点）。二进制按扩展名在打开之前就拦下，
 * 不开标签（打不开就说打不开，不交给别的程序）；超大文件由预览读了内容自己判，只读 + 一句说明。
 */

import { fileKind, isBinaryPath } from '@/api/fileKind'
import { listDocuments } from '@/api/knowledge'
import { useWindowStore } from '@/layout/windowStore'
import { fileBaseName, relativeSegments } from '@/lib/paths'
import { basesContaining } from '@/stores/knowledgeBases'
import { useWorkspaceStore } from '@/stores/workspaceStore'

/**
 * 这个 .wemd 文件对应哪个知识库里的哪一篇：磁盘上的相对路径（相对知识库根）对上清单里那一篇的 path。
 * 路径是 daemon 按索引给的，界面不拿标题反推文件名——那条规则只在 wem-knowledge 的 naming.rs 一处。
 * 只在根包住这个文件的知识库里找；对不上返回 null（不猜）。
 */
async function matchDocument(path: string): Promise<{ docId: string; root: string } | null> {
  for (const base of basesContaining(useWorkspaceStore.getState().list, path)) {
    const segments = relativeSegments(base.root, path)
    if (segments === null) continue
    const documents = await listDocuments(base.id).catch((error: unknown) => {
      console.warn(`[file] 列文档失败：${base.root}`, error)
      return []
    })
    const target = segments.join('/').toLowerCase()
    const hit = documents.find((summary) => summary.path.toLowerCase() === target)
    if (hit !== undefined) return { docId: hit.doc_id, root: base.root }
  }
  return null
}

/** 点一个文件：打开着的知识库从 workspaceStore 取（文件树手里只有路径） */
/** 返回 false = 没开（二进制）；文件树据此给一句说明 */
export async function openPathAsTab(path: string): Promise<boolean> {
  const { openTab } = useWindowStore.getState()
  if (isBinaryPath(path)) return false
  const name = fileBaseName(path)

  if (fileKind(path) === 'note') {
    const hit = await matchDocument(path)
    if (hit !== null) {
      openTab({
        id: hit.docId,
        kind: 'note',
        title: name.replace(/\.wemd$/i, ''),
        documentId: hit.docId,
        workspaceRoot: hit.root,
      })
      return true
    }
    // 哪个知识库都对不上：单文件文档，标签只记磁盘路径（和代码标签共用一个 id，重复打开就切过去）
    openTab({ id: path, kind: 'note', title: name, filePath: path })
    return true
  }

  openTab({ id: path, kind: 'code', title: name, filePath: path })
  return true
}
