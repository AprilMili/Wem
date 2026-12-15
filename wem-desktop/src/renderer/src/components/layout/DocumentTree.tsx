/**
 * DocumentTree — 右侧侧边栏「知识库」视图：知识库里有哪些文档，按所在的文件夹成树
 *
 * 知识库是全局的那一个（个人空间路径下的 .wem），跟当前在哪个上下文无关。列表来自 daemon 的
 * documents.list（整个工作空间一次给全，不一层层拉）；点一篇开笔记标签，开在焦点窗格——
 * 标签只记文档 id，句柄由编辑页从 workspaceStore 取（句柄只在一回 daemon 进程里有效，不随布局持久化）。
 * 文档变了（新建、改名、换文件夹、删除）daemon 会广播，这里跟着重拉，不自己维护那棵树。
 * 还没设个人空间路径就没有知识库；打不开的原因记在 workspaceStore.error，原样显示并给重试。
 */

import { useEffect, useState, type ReactNode } from 'react'
import { BookOpen, FileText, Folder, Plus } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { wsClient } from '@/api/ws'
import { useContextStore } from '@/layout/contextStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import type { DocumentSummary } from '@/types/knowledge'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function DocumentTree() {
  const personalDir = useContextStore((s) => s.personalDir)
  const workspace = useWorkspaceStore((s) => s.current)
  const openError = useWorkspaceStore((s) => s.error)
  const [listed, setListed] = useState<{ workspace: string | null; docs: DocumentSummary[] }>({
    workspace: null,
    docs: [],
  })
  const [error, setError] = useState<string | null>(null)

  // 换工作空间后旧的那份不显示
  const docs = listed.workspace === workspace ? listed.docs : []

  useEffect(() => {
    if (workspace === null) return
    let cancelled = false
    const load = (): void => {
      knowledgeApi
        .listDocuments(workspace)
        .then((next) => {
          if (cancelled) return
          setListed({ workspace, docs: next })
          setError(null)
        })
        .catch((cause: unknown) => {
          if (!cancelled) setError(describe(cause))
        })
    }
    load()
    // 文档增删改名都走广播，只认这个工作空间的
    const ours = (params: unknown): boolean =>
      knowledgeApi.isDocumentEvent(params) && params.workspace === workspace
    const offs = [
      wsClient.onNotification(knowledgeApi.DOCUMENT_CHANGED, (params) => {
        if (ours(params)) load()
      }),
      wsClient.onNotification(knowledgeApi.DOCUMENT_DELETED, (params) => {
        if (ours(params)) load()
      }),
    ]
    return () => {
      cancelled = true
      offs.forEach((off) => off())
    }
  }, [workspace])

  const openDoc = (doc: { id: string; title: string }): void => {
    if (workspace === null) return
    useWindowStore.getState().openTab({ id: doc.id, kind: 'note', title: doc.title || '无标题', documentId: doc.id })
  }

  const createDoc = (): void => {
    if (workspace === null) return
    void knowledgeApi
      .createDocument(workspace, '无标题文档')
      .then((snapshot) => openDoc(snapshot.document))
      .catch((cause: unknown) => setError(describe(cause)))
  }

  if (personalDir === '') {
    return (
      <EmptyState
        icon={BookOpen}
        title="还没有个人空间的路径"
        hint="到设置里给个人空间设一个路径。"
      />
    )
  }

  if (openError !== null) {
    return (
      <EmptyState
        icon={BookOpen}
        title="知识库打不开"
        hint={openError}
        action={
          <Button size="sm" onClick={() => void useWorkspaceStore.getState().open(personalDir)}>
            重试
          </Button>
        }
      />
    )
  }

  let body: ReactNode
  if (workspace === null) {
    body = <SkeletonList rows={5} />
  } else if (error !== null) {
    body = <EmptyState icon={BookOpen} title="列不出文档" hint={error} />
  } else if (docs.length === 0) {
    body = (
      <EmptyState
        icon={BookOpen}
        title="知识库里还没有文档"
        action={
          <Button size="sm" onClick={createDoc}>
            <Plus /> 新建文档
          </Button>
        }
      />
    )
  } else {
    // 按所在的文件夹排（根上的在前），文件夹变了一次画一行目录名
    const rows: ReactNode[] = []
    let currentFolder: string | null = null
    for (const doc of [...docs].sort((a, b) => a.folder.localeCompare(b.folder) || a.title.localeCompare(b.title))) {
      if (doc.folder !== currentFolder) {
        currentFolder = doc.folder
        if (doc.folder !== '') {
          rows.push(
            <div key={`folder:${doc.folder}`} className="flex items-center gap-1 px-2 pb-1 pt-2 text-xs text-muted-foreground">
              <Folder className="h-3 w-3 shrink-0" />
              <span className="truncate">{doc.folder}</span>
            </div>,
          )
        }
      }
      rows.push(
        <button
          key={doc.doc_id}
          onClick={() => openDoc({ id: doc.doc_id, title: doc.title })}
          title={doc.path || doc.title}
          className="flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left text-sm text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground cursor-pointer"
        >
          <FileText className="h-3.5 w-3.5 shrink-0" />
          <span className="min-w-0 flex-1 truncate">{doc.title || '无标题'}</span>
        </button>,
      )
    }
    body = rows
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {docs.length > 0 && (
        <Button variant="ghost" size="sm" className="m-2 self-start" onClick={createDoc} disabled={workspace === null}>
          <Plus /> 新建文档
        </Button>
      )}
      {body}
    </div>
  )
}
