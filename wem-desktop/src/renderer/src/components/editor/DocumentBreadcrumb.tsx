/**
 * DocumentBreadcrumb — 文档编辑页上方的路径面包屑：知识库名 › 文件夹 › 文档标题
 *
 * 与文件标签的面包屑同一结构；标题取编辑器会话里的实时值（改名时标签、标题与这里同步）。
 * 文件夹从文档清单读（与文档树共用同一条列文档接口与缓存），文档变了按 document.changed 重拉；
 * 拉不到时只留知识库名与标题，不打断编辑。
 */

import { Fragment, useEffect, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import type { DocumentList } from '@/api/generated/DocumentList'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'
import { CACHE_KEYS, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { fileBaseName } from '@/lib/paths'
import { useWorkspaceStore } from '@/stores/workspaceStore'

function cachedFolder(root: string, documentId: string): string | null {
  const cached = listCache.read<DocumentList | DocumentSummary[]>(CACHE_KEYS.docs(root))
  if (cached === null) return null
  const docs = Array.isArray(cached.value) ? cached.value : cached.value.documents
  return docs.find((doc) => doc.doc_id === documentId)?.folder ?? null
}

export function DocumentBreadcrumb({
  workspace,
  documentId,
  title,
}: {
  workspace: string
  documentId: string
  title: string
}) {
  const base = useWorkspaceStore((state) => state.list.find((entry) => entry.id === workspace) ?? null)
  const root = base?.root ?? null
  const cacheKey = root === null ? null : `${root}::${documentId}`
  const [seededFor, setSeededFor] = useState<string | null>(cacheKey)
  const [folder, setFolder] = useState<string | null>(() =>
    root === null ? null : cachedFolder(root, documentId),
  )
  if (seededFor !== cacheKey) {
    setSeededFor(cacheKey)
    setFolder(root !== null ? cachedFolder(root, documentId) : null)
  }

  useEffect(() => {
    if (root === null) return
    let cancelled = false
    const load = (): void => {
      void knowledgeApi
        .listDocuments(workspace)
        .then((docs) => {
          if (cancelled) return
          setFolder(docs.find((doc) => doc.doc_id === documentId)?.folder ?? null)
        })
        .catch(() => {
          // 面包屑是辅助信息：列文档失败时保留已知路径，编辑照常
        })
    }
    load()
    const offOpen = wsClient.onOpen(load)
    const offChanged = wsClient.onNotification(knowledgeApi.DOCUMENT_CHANGED, (params) => {
      if (knowledgeApi.isDocumentEvent(params) && params.workspace === workspace && params.doc_id === documentId) {
        load()
      }
    })
    return () => {
      cancelled = true
      offOpen()
      offChanged()
    }
  }, [workspace, root, documentId])

  const baseName = base?.name ?? (root === null ? '' : fileBaseName(root))
  if (baseName === '') return null
  const folders = (folder ?? '').split('/').filter((segment) => segment !== '')
  const documentTitle = title || '无标题'
  const crumbs = [baseName, ...folders, documentTitle]

  return (
    <nav
      aria-label="文档所在位置"
      data-slot="document-breadcrumb"
      className="flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden text-xs text-muted-foreground"
    >
      {crumbs.map((crumb, index) => (
        <Fragment key={`${index}:${crumb}`}>
          {index > 0 && <ChevronRight className="size-3 shrink-0" aria-hidden="true" />}
          <span
            className={`min-w-0 truncate px-1 ${index === crumbs.length - 1 ? 'font-medium text-foreground' : ''}`}
            aria-current={index === crumbs.length - 1 ? 'page' : undefined}
          >
            {crumb}
          </span>
        </Fragment>
      ))}
    </nav>
  )
}