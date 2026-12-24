/**
 * DocumentTree — 右侧侧边栏「知识库」视图：知识库里有哪些文档，按所在的文件夹成树
 *
 * 树顶是知识库的切换列表（KnowledgeSwitcher）：全局那个加工作台里的若干个一起列，点一个换当前选中。
 * 工作台选中的文件夹里一个知识库都没找到时，树顶下面给一句说明和「初始化知识库…」入口；找到的由
 * workspaceStore 发现并逐个打开，直接在切换列表里。
 * 文档列表来自 daemon 的 documents.list（整个知识库一次给全，不一层层拉）；点一篇开笔记标签，开在
 * 焦点窗格——标签只记文档 id 和它属于哪个知识库（根路径），句柄由编辑页按根从 workspaceStore 找
 * （句柄只在一回 daemon 进程里有效，不随布局持久化）。文档变了（新建、改名、换文件夹、删除）daemon
 * 会广播，这里跟着重拉，不自己维护那棵树。打不开的原因记在 workspaceStore.error，原样显示并给重试。
 *
 * 当前编辑的是一篇不在知识库里的单文件时，文档树用不上：显示「这篇文档不在知识库里」和收录入口。
 * 从文件树拖一个 .wemd 到某个文件夹行（或列表空白处 = 根）上，就把它收录进当前选中的知识库的
 * 那个文件夹（documents.collect，见 collect.ts）。
 *
 * stale-while-revalidate：文档列表上一次的结果按知识库的根目录缓存在 localStorage（listCache），
 * 选中的知识库一换就用缓存立刻画（超过 TTL 的淡着显示），documents.list 回来再静默替换；连上 WS
 * 之前拉失败的，每次连接打开（onOpen）补拉。骨架屏只在 150ms 还没数据时才出现。
 */

import { useEffect, useState, type DragEvent, type ReactNode } from 'react'
import { BookOpen, BookPlus, FileText, Folder, Plus } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { fileKind } from '@/api/fileKind'
import { CACHE_KEYS, isStale, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { activeTab } from '@/layout/windowModel'
import { FILE_DRAG_TYPE } from '@/lib/dragTypes'
import { fileBaseName, relativeSegments } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { SkeletonList } from '@/components/ui/skeleton'
import { collectToKnowledge } from './collect'
import { CollectDialog } from './CollectDialog'
import { InitKnowledgeDialog } from './InitKnowledgeDialog'
import { KnowledgeSwitcher } from './KnowledgeSwitcher'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** 两条路径说的是不是同一个文件夹：按路径段比（Windows 不分大小写、两种分隔符都认） */
function isSameFolder(a: string, b: string): boolean {
  return relativeSegments(a, b)?.length === 0
}

export function DocumentTree() {
  const personalDir = useFolderStore((s) => s.personalDir)
  const workbench = useFolderStore((s) => s.dir)
  const bases = useWorkspaceStore((s) => s.list)
  const workspace = useWorkspaceStore((s) => s.current)
  const root = useWorkspaceStore((s) => s.root)
  const openError = useWorkspaceStore((s) => s.error)
  // 焦点标签是不在知识库里的单文件笔记：文档树用不上，给收录入口
  const active = useWindowStore((s) => activeTab(s.panes))
  const looseFile =
    active !== null && active.kind === 'note' && active.documentId === undefined && active.filePath !== undefined
      ? active.filePath
      : null
  const [listed, setListed] = useState<{ key: string | null; docs: DocumentSummary[]; at: number | null }>({
    key: null,
    docs: [],
    at: null,
  })
  const [error, setError] = useState<string | null>(null)
  const [initOpen, setInitOpen] = useState(false)
  const [collectPath, setCollectPath] = useState<string | null>(null)
  /** 收录失败的原因（拖放或弹框）：显示在树顶下面，下一次操作清掉 */
  const [notice, setNotice] = useState<string | null>(null)
  /** 正拖着文件悬在哪个文件夹上（'' 是根）：高亮它；没在拖是 null */
  const [dropFolder, setDropFolder] = useState<string | null>(null)

  // 换选中的知识库：先拿这个根目录的缓存立刻画（渲染期重置，不产生级联渲染）
  const [seededFor, setSeededFor] = useState<string | null>(null)
  if (seededFor !== root) {
    setSeededFor(root)
    const cached = root === null ? null : listCache.read<DocumentSummary[]>(CACHE_KEYS.docs(root))
    setListed({ key: root, docs: cached?.value ?? [], at: cached?.at ?? null })
    setError(null)
    setNotice(null)
  }

  // 不是这个根目录的那份不显示
  const docs = listed.key === root ? listed.docs : []
  const stale = listed.at !== null && isStale(listed.at)
  const loading = workspace === null || listed.at === null
  const showSkeleton = useDelayed(loading && openError === null)
  /** 工作台选了文件夹，但它的树里一个知识库都没有（发现的、初始化的都没有）：给初始化入口 */
  const workbenchHasBase =
    workbench !== null &&
    bases.some((base) => base.scope.kind === 'workbench' && isSameFolder(base.scope.folder, workbench))

  useEffect(() => {
    if (workspace === null || root === null) return
    let cancelled = false
    const cacheKey = CACHE_KEYS.docs(root)
    const load = (): void => {
      knowledgeApi
        .listDocuments(workspace)
        .then((next) => {
          if (cancelled) return
          const at = Date.now()
          setListed({ key: root, docs: next, at })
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
    // 文档增删改名都走广播，只认这个知识库的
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
  }, [workspace, root])

  const openDoc = (doc: { id: string; title: string }): void => {
    if (workspace === null) return
    useWindowStore.getState().openTab({
      id: doc.id,
      kind: 'note',
      title: doc.title || '无标题',
      documentId: doc.id,
      workspaceRoot: root ?? undefined,
    })
  }

  const createDoc = (): void => {
    if (workspace === null) return
    void knowledgeApi
      .createDocument(workspace, '无标题文档')
      .then((snapshot) => openDoc(snapshot.document))
      .catch((cause: unknown) => setError(describe(cause)))
  }

  /** 拖进某个文件夹（'' 是根）的 .wemd：收录进当前选中的知识库的它里面 */
  const collectDropped = (folder: string, path: string): void => {
    const target = bases.find((base) => base.id === workspace)
    if (target === undefined) return
    if (fileKind(path) !== 'note') {
      setNotice('只有 .wemd 文档能收录进知识库')
      return
    }
    setNotice(null)
    void collectToKnowledge(target, folder, path)
      .catch((cause: unknown) => setNotice(`收录失败：${describe(cause)}`))
  }

  /** 文件夹行、以及整块列表（= 根）：接住从文件树拖过来的 .wemd */
  const dropTarget = (folder: string): Pick<React.HTMLAttributes<HTMLDivElement>, 'onDragOver' | 'onDragLeave' | 'onDrop'> => ({
    onDragOver: (event: DragEvent<HTMLDivElement>) => {
      if (!event.dataTransfer.types.includes(FILE_DRAG_TYPE)) return
      // 不拦 dragover 就没有 drop
      event.preventDefault()
      event.stopPropagation()
      event.dataTransfer.dropEffect = 'copy'
      setDropFolder(folder)
    },
    onDragLeave: (event: DragEvent<HTMLDivElement>) => {
      const next = event.relatedTarget
      if (next instanceof Node && event.currentTarget.contains(next)) return
      setDropFolder((held) => (held === folder ? null : held))
    },
    onDrop: (event: DragEvent<HTMLDivElement>) => {
      if (!event.dataTransfer.types.includes(FILE_DRAG_TYPE)) return
      event.preventDefault()
      event.stopPropagation()
      setDropFolder(null)
      const path = event.dataTransfer.getData(FILE_DRAG_TYPE)
      if (path !== '') collectDropped(folder, path)
    },
  })

  let body: ReactNode
  if (looseFile !== null) {
    body = (
      <EmptyState
        icon={BookOpen}
        title="这篇文档不在知识库里"
        hint="它在磁盘上单独放着，文档树和搜索都还找不到它；收录进知识库之后就有了。"
        action={
          <Button size="sm" onClick={() => setCollectPath(looseFile)}>
            <BookPlus /> 收录到知识库…
          </Button>
        }
      />
    )
  } else if (personalDir === '' && bases.length === 0) {
    body = (
      <EmptyState
        icon={BookOpen}
        title="还没有个人空间的路径"
        hint="到设置里给个人空间设一个路径；或者在左侧工作台选一个文件夹，在它下面初始化一个知识库。"
      />
    )
  } else if (openError !== null) {
    body = (
      <EmptyState
        icon={BookOpen}
        title="知识库打不开"
        hint={openError}
        action={
          personalDir === '' ? undefined : (
            <Button size="sm" onClick={() => void useWorkspaceStore.getState().open(personalDir)}>
              重试
            </Button>
          )
        }
      />
    )
  } else if (workspace !== null && error !== null) {
    body = <EmptyState icon={BookOpen} title="列不出文档" hint={error} />
  } else if (loading) {
    // 快的时候什么都不画（不闪骨架）；慢了才淡入骨架
    body = showSkeleton ? <SkeletonList rows={5} /> : null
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
            <div
              key={`folder:${doc.folder}`}
              {...dropTarget(doc.folder)}
              className={`flex items-center gap-1 rounded-sm px-2 pb-1 pt-2 text-xs text-muted-foreground ${
                dropFolder === doc.folder ? 'bg-primary/15 text-foreground' : ''
              }`}
            >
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
      <div
        {...dropTarget('')}
        className={`rounded-md ${dropFolder === '' ? 'bg-primary/10' : ''} ${stale ? 'opacity-60' : ''}`}
        title={stale ? '这是缓存的旧列表，正在刷新' : undefined}
      >
        {rows}
      </div>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center px-1.5 pt-1.5">
        <KnowledgeSwitcher onInit={() => setInitOpen(true)} />
      </div>
      {looseFile === null && workbench !== null && !workbenchHasBase && (
        <div className="mx-2 mt-1 flex items-center gap-2 rounded-md border border-border-subtle px-2 py-1.5">
          <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
            「{fileBaseName(workbench)}」里还没有知识库
          </span>
          <Button size="xs" variant="secondary" onClick={() => setInitOpen(true)}>
            初始化知识库…
          </Button>
        </div>
      )}
      {notice !== null && (
        <p className="mx-2 mt-1 rounded-sm bg-destructive/10 px-2 py-1 text-xs text-destructive">{notice}</p>
      )}
      {docs.length > 0 && openError === null && looseFile === null && (
        <Button variant="ghost" size="sm" className="m-2 self-start" onClick={createDoc} disabled={workspace === null}>
          <Plus /> 新建文档
        </Button>
      )}
      {body}
      {initOpen && workbench !== null && (
        <InitKnowledgeDialog folder={workbench} onClose={() => setInitOpen(false)} />
      )}
      {collectPath !== null && <CollectDialog path={collectPath} onClose={() => setCollectPath(null)} />}
    </div>
  )
}
