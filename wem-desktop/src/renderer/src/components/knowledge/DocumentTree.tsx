/**
 * DocumentTree — 右侧侧边栏「知识库」视图：知识库里有哪些文档，按所在的文件夹成树
 *
 * 知识库是全局的那一个（个人空间路径下的 .wem），跟当前在哪个上下文无关。列表来自 daemon 的
 * documents.list（整个工作空间一次给全，不一层层拉）；点一篇开笔记标签，开在焦点窗格——
 * 标签只记文档 id，句柄由编辑页从 workspaceStore 取（句柄只在一回 daemon 进程里有效，不随布局持久化）。
 * 文档变了（新建、改名、换文件夹、删除）daemon 会广播，这里跟着重拉，不自己维护那棵树。
 * 还没设个人空间路径就没有知识库；打不开的原因记在 workspaceStore.error，原样显示并给重试。
 *
 * stale-while-revalidate：文档列表上一次的结果按个人空间路径缓存在 localStorage（listCache），
 * 路径一知道就用缓存立刻画（超过 TTL 的淡着显示），工作空间打开、documents.list 回来再静默替换；
 * 连上 WS 之前拉失败的，每次连接打开（onOpen）补拉。骨架屏只在 150ms 还没数据时才出现。
 */

import { useEffect, useState, type ReactNode } from 'react'
import { BookOpen, FileText, Folder, Plus } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { CACHE_KEYS, isStale, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function DocumentTree() {
  const personalDir = useFolderStore((s) => s.personalDir)
  const workspace = useWorkspaceStore((s) => s.current)
  const openError = useWorkspaceStore((s) => s.error)
  const [listed, setListed] = useState<{ key: string | null; docs: DocumentSummary[]; at: number | null }>({
    key: null,
    docs: [],
    at: null,
  })
  const [error, setError] = useState<string | null>(null)

  // 换个人空间路径：先拿这个路径的缓存立刻画（渲染期重置，不产生级联渲染）
  const [seededFor, setSeededFor] = useState<string | null>(null)
  if (seededFor !== personalDir) {
    setSeededFor(personalDir)
    const cached = personalDir === '' ? null : listCache.read<DocumentSummary[]>(CACHE_KEYS.docs(personalDir))
    setListed({ key: personalDir, docs: cached?.value ?? [], at: cached?.at ?? null })
  }

  // 不是这个路径的那份不显示
  const docs = listed.key === personalDir ? listed.docs : []
  const stale = listed.at !== null && isStale(listed.at)
  const loading = workspace === null || listed.at === null
  const showSkeleton = useDelayed(loading && openError === null)

  useEffect(() => {
    if (workspace === null) return
    let cancelled = false
    const cacheKey = CACHE_KEYS.docs(personalDir)
    const load = (): void => {
      knowledgeApi
        .listDocuments(workspace)
        .then((next) => {
          if (cancelled) return
          const at = Date.now()
          setListed({ key: personalDir, docs: next, at })
          setError(null)
          listCache.write(cacheKey, next, at)
        })
        .catch((cause: unknown) => {
          if (!cancelled) setError(describe(cause))
        })
    }
    load()
    // 连上之前发出的会被拒：每次连上都补拉一遍
    const offOpen = wsClient.onOpen(load)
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
      offOpen()
      offs.forEach((off) => off())
    }
  }, [workspace, personalDir])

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
  if (loading && error === null) {
    // 快的时候什么都不画（不闪骨架）；慢了才淡入骨架
    body = showSkeleton ? <SkeletonList rows={5} /> : null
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
    body = (
      <div className={stale ? 'opacity-60' : undefined} title={stale ? '这是缓存的旧列表，正在刷新' : undefined}>
        {rows}
      </div>
    )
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
