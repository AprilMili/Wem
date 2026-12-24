/**
 * DocumentTree — 右侧「知识库」视图（只针对个人空间的全局知识库），以及给左侧工作台区块复用的文档树内核
 *
 * 右侧只显示全局那个：全局知识库的句柄由 workspaceStore 记着，列表与句柄只在同一回 daemon 进程里有效；
 * 焦点标签是一篇不在知识库里的单文件时，这里换「这篇文档不在知识库里」和收录入口。
 * 工作台里的知识库由左侧 WorkspaceKnowledgeSection 逐库展开，每个库里渲染一份 KnowledgeDocumentTree。
 *
 * 文档列表来自 daemon 的 documents.list（整个知识库一次给全，不一层层拉），文档与文件夹清单
 * 合成树（空文件夹也显示）；点一篇开笔记标签，开在焦点窗格——标签只记文档 id 和它属于哪个知识库
 * （根路径），句柄由编辑页按根从 workspaceStore 找。文档变了（新建、改名、换文件夹、删除）
 * daemon 会广播，这里跟着重拉，不自己维护那棵树。
 *
 * 当前编辑的是单文件笔记时，右侧用不上文档树：显示「这篇文档不在知识库里」和收录入口。
 * 从文件树拖一个 .wemd 到某个文件夹行（或空白处 = 根）上，就把它收录进这份文档树对应的知识库。
 *
 * stale-while-revalidate：文档列表上一次的结果按知识库的根目录缓存在 localStorage（listCache），
 * 换知识库标记就用缓存立刻画（超过 TTL 的淡着显示），documents.list 回来再静默替换；连上 WS 之前
 * 拉失败的，每次连接打开（onOpen）补拉。骨架屏只在 150ms 还没数据时才出现。
 * 列表拉取失败与单次动作失败分开：前者在树里给重试，后者只在树顶一条横幅说清。
 */

import { useEffect, useMemo, useState, type DragEvent, type ReactNode } from 'react'
import { BookOpen, BookPlus, FileText, Folder, FolderPlus, Plus, Trash2 } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { fileKind } from '@/api/fileKind'
import { CACHE_KEYS, isStale, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { activeTab } from '@/layout/windowModel'
import { DOC_DRAG_TYPE, FILE_DRAG_TYPE } from '@/lib/fileDrag'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Button } from '@/components/ui/button'
import { EmptyState } from '@/components/ui/empty-state'
import { Input } from '@/components/ui/input'
import { SkeletonList } from '@/components/ui/skeleton'
import { collectToKnowledge } from './collect'
import { CollectDialog } from './CollectDialog'
import {
  buildKnowledgeTree,
  folderDeleteBlockReason,
  folderIsEmpty,
  normalizeFolderPath,
  type FolderNode,
} from './knowledgeTree'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'
import type { DocumentList } from '@/api/generated/DocumentList'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** 旧缓存可能只存了文档数组（还没有文件夹清单）：读的时候兼容，按没有文件夹算 */
function readCachedTree(root: string): {
  docs: DocumentSummary[]
  folderPaths: string[]
  at: number | null
} {
  const cached = listCache.read<DocumentList | DocumentSummary[]>(CACHE_KEYS.docs(root))
  if (cached === null) return { docs: [], folderPaths: [], at: null }
  const value = cached.value
  if (Array.isArray(value)) return { docs: value, folderPaths: [], at: cached.at }
  return {
    docs: value.documents ?? [],
    folderPaths: (value.folders ?? []).map((folder) => folder.path),
    at: cached.at,
  }
}

// ─── 文档树内核（右侧面板与左侧工作台区块共用） ─────────────────

export function KnowledgeDocumentTree({
  workspace,
  root,
  compact = false,
}: {
  /** 这份文档树对应知识库的句柄 */
  workspace: string
  /** 它的根目录规范路径：缓存键、标签归属、收录目标都用它 */
  root: string
  /** 左侧工作台区块里的紧凑版：空态 / 错误 / 加载都收成一行，不占满半屏 */
  compact?: boolean
}) {
  // 焦点标签是不在知识库里的单文件笔记（相邻文档高亮用）
  const active = useWindowStore((s) => activeTab(s.panes))
  const [listed, setListed] = useState<{
    key: string | null
    docs: DocumentSummary[]
    folderPaths: string[]
    at: number | null
  }>({ key: null, docs: [], folderPaths: [], at: null })
  /** 列文档失败的原因 */
  const [error, setError] = useState<string | null>(null)
  /** 单次动作（新建、删除、移动、收录）失败的原因：树顶一条横幅，不把整棵树换掉 */
  const [notice, setNotice] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  /** 正拖着文件/文档悬在哪个文件夹上（'' 是根）：高亮它；没在拖是 null */
  const [dropFolder, setDropFolder] = useState<string | null>(null)
  /** 「新建文件夹」行内表单开着没有，以及草稿路径 */
  const [creatingFolder, setCreatingFolder] = useState(false)
  const [folderDraft, setFolderDraft] = useState('')

  // 换知识库：先拿这个根目录的缓存立刻画（渲染期重置，不产生级联渲染）
  const [seededFor, setSeededFor] = useState<string | null>(null)
  if (seededFor !== root) {
    setSeededFor(root)
    const cached = readCachedTree(root)
    setListed({ key: root, docs: cached.docs, folderPaths: cached.folderPaths, at: cached.at })
    setError(null)
    setNotice(null)
    setDropFolder(null)
    setCreatingFolder(false)
    setFolderDraft('')
  }

  // 不是这个根目录的那份不显示
  const docs = listed.key === root ? listed.docs : []
  const tree = useMemo(
    () =>
      buildKnowledgeTree(
        listed.key === root ? listed.docs : [],
        listed.key === root ? listed.folderPaths : [],
      ),
    [listed, root],
  )
  const hasAny = docs.length > 0 || tree.folderPaths.length > 0
  const stale = listed.at !== null && isStale(listed.at)
  const loading = listed.at === null && error === null
  const showSkeleton = useDelayed(loading)

  useEffect(() => {
    let cancelled = false
    const cacheKey = CACHE_KEYS.docs(root)
    const load = (): void => {
      knowledgeApi
        .listDocumentsAndFolders(workspace)
        .then((next) => {
          if (cancelled) return
          const at = Date.now()
          setListed({
            key: root,
            docs: next.documents,
            folderPaths: next.folders.map((folder) => folder.path),
            at,
          })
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
    // 文档增删改名、文件夹增删都走文档事件广播，只认这个知识库的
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
  }, [workspace, root, attempt])

  const retry = (): void => {
    setError(null)
    setAttempt((value) => value + 1)
  }

  const refreshList = (): void => {
    setAttempt((value) => value + 1)
  }

  const openDoc = (doc: { id: string; title: string }): void => {
    useWindowStore.getState().openTab({
      id: doc.id,
      kind: 'note',
      title: doc.title || '无标题',
      documentId: doc.id,
      workspaceRoot: root,
    })
  }

  /** 在指定文件夹（'' 是根）里新建一篇空文档并打开它 */
  const createDocIn = (folder: string): void => {
    setNotice(null)
    void knowledgeApi
      .createDocument(workspace, '无标题文档', folder)
      .then((snapshot) => {
        openDoc(snapshot.document)
        refreshList()
      })
      .catch((cause: unknown) => setNotice(`新建文档失败：${describe(cause)}`))
  }

  const submitFolder = (event: React.FormEvent<HTMLFormElement>): void => {
    event.preventDefault()
    const path = normalizeFolderPath(folderDraft)
    if (path === '') {
      setNotice('文件夹名字不能为空')
      return
    }
    setNotice(null)
    void knowledgeApi
      .createFolder(workspace, path)
      .then(() => {
        setFolderDraft('')
        setCreatingFolder(false)
        refreshList()
      })
      .catch((cause: unknown) => setNotice(`新建文件夹失败：${describe(cause)}`))
  }

  const removeFolder = (path: string): void => {
    setNotice(null)
    void knowledgeApi
      .deleteFolder(workspace, path)
      .then(refreshList)
      .catch((cause: unknown) => setNotice(`删除文件夹失败：${describe(cause)}`))
  }

  /** 文档拖到文件夹上：换了文件夹（同文件夹不动作）；daemon 的 rename 得带回 folder */
  const moveDoc = (doc: DocumentSummary, folder: string): void => {
    if (normalizeFolderPath(doc.folder) === folder) return
    setNotice(null)
    void knowledgeApi
      .renameDocument(workspace, doc.doc_id, doc.title || '无标题', undefined, folder)
      .then(async () => {
        const next = await knowledgeApi.listDocumentsAndFolders(workspace)
        const moved = next.documents.find((item) => item.doc_id === doc.doc_id)
        if (moved !== undefined && normalizeFolderPath(moved.folder) !== folder) {
          setNotice('移动文档失败：daemon 还不支持把文档换到别的文件夹')
          return
        }
        refreshList()
      })
      .catch((cause: unknown) => setNotice(`移动文档失败：${describe(cause)}`))
  }

  /** 拖进某个文件夹（'' 是根）的 .wemd：收录进这份树对应的知识库的它里面 */
  const collectDropped = (folder: string, path: string): void => {
    if (fileKind(path) !== 'note') {
      setNotice('只有 .wemd 文档能收录进知识库')
      return
    }
    setNotice(null)
    void collectToKnowledge({ id: workspace, root }, folder, path).catch((cause: unknown) =>
      setNotice(`收录失败：${describe(cause)}`),
    )
  }

  /** 文件夹行、以及整块列表（= 根）：接住从文件树拖来的 .wemd（收录）或文档树里拖来的文档（换文件夹） */
  const dropTarget = (folder: string): Pick<React.HTMLAttributes<HTMLDivElement>, 'onDragOver' | 'onDragLeave' | 'onDrop'> => ({
    onDragOver: (event: DragEvent<HTMLDivElement>) => {
      const hasFile = event.dataTransfer.types.includes(FILE_DRAG_TYPE)
      const hasDoc = event.dataTransfer.types.includes(DOC_DRAG_TYPE)
      if (!hasFile && !hasDoc) return
      // 不拦 dragover 就没有 drop
      event.preventDefault()
      event.stopPropagation()
      event.dataTransfer.dropEffect = hasDoc ? 'move' : 'copy'
      setDropFolder(folder)
    },
    onDragLeave: (event: DragEvent<HTMLDivElement>) => {
      const next = event.relatedTarget
      if (next instanceof Node && event.currentTarget.contains(next)) return
      setDropFolder((held) => (held === folder ? null : held))
    },
    onDrop: (event: DragEvent<HTMLDivElement>) => {
      const hasFile = event.dataTransfer.types.includes(FILE_DRAG_TYPE)
      const hasDoc = event.dataTransfer.types.includes(DOC_DRAG_TYPE)
      if (!hasFile && !hasDoc) return
      event.preventDefault()
      event.stopPropagation()
      setDropFolder(null)
      if (hasDoc) {
        const docId = event.dataTransfer.getData(DOC_DRAG_TYPE)
        const doc = docs.find((item) => item.doc_id === docId)
        if (doc !== undefined) moveDoc(doc, folder)
        return
      }
      const path = event.dataTransfer.getData(FILE_DRAG_TYPE)
      if (path !== '') collectDropped(folder, path)
    },
  })

  const docButton = (doc: DocumentSummary): ReactNode => {
    const isActiveDoc = active !== null && active.kind === 'note' && active.documentId === doc.doc_id
    return (
      <Button
        key={doc.doc_id}
        type="button"
        variant="ghost"
        size="sm"
        draggable
        onDragStart={(event) => {
          event.dataTransfer.setData(DOC_DRAG_TYPE, doc.doc_id)
          event.dataTransfer.effectAllowed = 'move'
        }}
        onClick={() => openDoc({ id: doc.doc_id, title: doc.title })}
        title={doc.path || doc.title}
        className={`h-auto w-full justify-start gap-2 px-2 py-2 text-sm font-normal ${
          isActiveDoc ? 'bg-accent text-foreground' : 'text-muted-foreground'
        }`}
      >
        <FileText className="size-3.5 shrink-0" />
        <span className="min-w-0 flex-1 truncate text-left">{doc.title || '无标题'}</span>
      </Button>
    )
  }

  const folderRow = (node: FolderNode): ReactNode => {
    const reason = folderDeleteBlockReason(node)
    const empty = folderIsEmpty(node)
    return (
      <div
        key={`folder:${node.path}`}
        {...dropTarget(node.path)}
        className={`rounded-md ${dropFolder === node.path ? 'bg-primary/10' : ''}`}
      >
        <div className="group flex items-center gap-1 rounded-sm px-2 py-1 text-xs text-muted-foreground">
          <Folder className="size-3 shrink-0" />
          <span className="min-w-0 flex-1 truncate" title={node.path}>
            {node.name}
          </span>
          {empty && <span className="shrink-0 text-muted-foreground">空</span>}
          <span className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={`在 ${node.path} 新建文档`}
              title="在此新建文档"
              className="text-muted-foreground"
              onClick={() => createDocIn(node.path)}
            >
              <Plus />
            </Button>
            <span title={reason ?? `删除空文件夹 ${node.path}`} className="inline-flex">
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={`删除文件夹 ${node.path}`}
                aria-disabled={reason !== null}
                className="text-muted-foreground hover:text-danger aria-disabled:opacity-40"
                onClick={() => {
                  if (reason !== null) {
                    setNotice(reason)
                    return
                  }
                  removeFolder(node.path)
                }}
              >
                <Trash2 />
              </Button>
            </span>
          </span>
        </div>
        {(node.docs.length > 0 || node.children.length > 0) && (
          <div className="ml-3">
            {node.docs.map(docButton)}
            {node.children.map(folderRow)}
          </div>
        )}
      </div>
    )
  }

  const folderForm = (
    <form
      className={`flex flex-wrap items-center gap-1 ${compact ? 'px-1 pb-1' : 'px-2 pb-2'}`}
      onSubmit={submitFolder}
    >
      <Input
        autoFocus
        value={folderDraft}
        aria-label="新文件夹路径"
        placeholder="文件夹路径，如 资料/读书"
        onChange={(event) => {
          setFolderDraft(event.target.value)
          setNotice(null)
        }}
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return
          event.preventDefault()
          setCreatingFolder(false)
          setFolderDraft('')
        }}
        className="h-7 min-w-0 flex-1 text-xs"
      />
      <Button type="submit" variant="outline" size="xs" className="shrink-0">
        创建
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="xs"
        className="shrink-0 text-muted-foreground"
        onClick={() => {
          setCreatingFolder(false)
          setFolderDraft('')
        }}
      >
        取消
      </Button>
    </form>
  )

  const treeToolbar = (
    <div className={`flex flex-wrap items-center gap-1 ${compact ? 'px-1 pb-1' : 'px-2 pt-1'}`}>
      <Button
        variant="ghost"
        size={compact ? 'xs' : 'sm'}
        className="text-muted-foreground"
        onClick={() => createDocIn('')}
      >
        <Plus /> 新建文档
      </Button>
      <Button
        variant="ghost"
        size={compact ? 'xs' : 'sm'}
        className="text-muted-foreground"
        onClick={() => setCreatingFolder(true)}
      >
        <FolderPlus /> 新建文件夹
      </Button>
    </div>
  )

  let body: ReactNode
  if (loading) {
    // 快的时候什么都不画（不闪骨架）；慢了才淡入骨架
    body = showSkeleton ? <SkeletonList rows={compact ? 2 : 5} className="p-2" /> : null
  } else if (error !== null && !hasAny) {
    body = compact ? (
      <div className="flex items-center gap-2 px-2 py-1 text-xs text-danger">
        <span className="min-w-0 flex-1 truncate" title={error}>
          列不出文档：{error}
        </span>
        <Button variant="ghost" size="xs" className="shrink-0" onClick={retry}>
          重试
        </Button>
      </div>
    ) : (
      <EmptyState
        icon={BookOpen}
        title="列不出文档"
        hint={error}
        action={
          <Button size="sm" onClick={retry}>
            重试
          </Button>
        }
      />
    )
  } else if (!hasAny) {
    body = compact ? (
      <div
        {...dropTarget('')}
        className={`flex flex-col rounded-md ${dropFolder === '' ? 'bg-primary/10' : ''}`}
      >
        <p className="px-2 py-1 text-xs leading-relaxed text-muted-foreground">还没有文档</p>
        <div className="flex flex-wrap items-center gap-1 px-1 pb-1">
          <Button
            variant="ghost"
            size="xs"
            className="text-muted-foreground"
            onClick={() => createDocIn('')}
          >
            <Plus /> 新建文档
          </Button>
          <Button
            variant="ghost"
            size="xs"
            className="text-muted-foreground"
            onClick={() => setCreatingFolder(true)}
          >
            <FolderPlus /> 新建文件夹
          </Button>
        </div>
        {creatingFolder && folderForm}
      </div>
    ) : (
      <div
        {...dropTarget('')}
        className={`flex flex-1 flex-col rounded-md ${dropFolder === '' ? 'bg-primary/10' : ''}`}
      >
        <EmptyState
          icon={BookOpen}
          title="知识库里还没有文档"
          hint="点下面的按钮新建一篇或一个文件夹；或者把文件树里的 .wemd 拖到这里，收录进知识库根目录。"
          action={
            <div className="flex flex-wrap items-center justify-center gap-2">
              <Button size="sm" onClick={() => createDocIn('')}>
                <Plus /> 新建文档
              </Button>
              <Button size="sm" variant="outline" onClick={() => setCreatingFolder(true)}>
                <FolderPlus /> 新建文件夹
              </Button>
            </div>
          }
        />
        {creatingFolder && folderForm}
      </div>
    )
  } else {
    body = (
      <div
        {...dropTarget('')}
        className={`rounded-md ${dropFolder === '' ? 'bg-primary/10' : ''} ${stale ? 'opacity-60' : ''}`}
        title={stale ? '这是缓存的旧列表，正在刷新' : undefined}
      >
        {tree.rootDocs.map(docButton)}
        {tree.folders.map(folderRow)}
      </div>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {notice !== null ? (
        <p
          role="alert"
          className={`${compact ? 'mx-1 mb-1' : 'mx-2 mt-1'} select-text rounded-sm bg-danger/10 px-2 py-1 text-xs text-danger`}
        >
          {notice}
        </p>
      ) : null}
      {error !== null && hasAny && (
        <div className={`${compact ? 'mx-1' : 'mx-2 mt-1'} flex items-center gap-2 text-xs text-danger`}>
          <span className="min-w-0 flex-1 truncate" title={error}>
            刷新失败：{error}
          </span>
          <Button variant="ghost" size="xs" className="shrink-0" onClick={retry}>
            重试
          </Button>
        </div>
      )}
      {hasAny && treeToolbar}
      {hasAny && creatingFolder && folderForm}
      {body}
    </div>
  )
}

// ─── 右侧知识库视图：只显示全局知识库 ───────────────────────────

export function DocumentTree() {
  const personalDir = useFolderStore((s) => s.personalDir)
  const globalBase = useWorkspaceStore((s) => s.list.find((base) => base.scope.kind === 'global') ?? null)
  const openError = useWorkspaceStore((s) => s.error)
  // 焦点标签是不在知识库里的单文件笔记：文档树用不上，给收录入口
  const active = useWindowStore((s) => activeTab(s.panes))
  const looseFile =
    active !== null && active.kind === 'note' && active.documentId === undefined && active.filePath !== undefined
      ? active.filePath
      : null
  const [collectPath, setCollectPath] = useState<string | null>(null)
  const waitingGlobal = globalBase === null && openError === null && personalDir !== ''
  const showSkeleton = useDelayed(waitingGlobal)

  if (looseFile !== null) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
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
        {collectPath !== null && <CollectDialog path={collectPath} onClose={() => setCollectPath(null)} />}
      </div>
    )
  }

  let body: ReactNode
  if (personalDir === '' && globalBase === null) {
    body = (
      <EmptyState
        icon={BookOpen}
        title="还没有个人空间的路径"
        hint="到设置里给个人空间设一个路径；右侧只显示个人空间里的那个全局知识库。"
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
            <Button size="sm" onClick={() => void useWorkspaceStore.getState().open(personalDir).catch(() => undefined)}>
              重试
            </Button>
          )
        }
      />
    )
  } else if (globalBase === null) {
    body = showSkeleton ? <SkeletonList rows={5} /> : null
  } else {
    body = <KnowledgeDocumentTree workspace={globalBase.id} root={globalBase.root} />
  }

  return <div className="flex min-h-0 flex-1 flex-col">{body}</div>
}
