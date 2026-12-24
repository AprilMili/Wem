/**
 * DocumentTree — 右侧「知识库」视图（只针对个人空间的全局知识库），以及给左侧工作台区块复用的文档树内核
 *
 * 显示、键盘、右键菜单与就地改名/新建和文件树共用 components/tree 那一套；这里负责
 * 文档/文件夹的清单、折叠（按库根记在 documentFolderFold）、拖动换文件夹、新建/改名/删除与事件刷新。
 * 文档删除走 fs.delete（文档包移进系统回收站，工作空间 watcher 会跟着重扫）；
 * 空文件夹删除走 folders.delete，只删空目录。
 *
 * 外部变化由工作空间 watcher 的 document.* 事件与 fs.changed 带来；列表拉取失败在树里给重试，
 * 单次动作失败在树顶一条横幅说明。
 */

import { useEffect, useMemo, useRef, useState, type DragEvent, type ReactNode } from 'react'
import {
  BookOpen,
  ChevronsUp,
  FilePlus,
  FolderPlus,
  Link2,
  Pencil,
  RefreshCw,
  Trash2,
} from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { FS_CHANGED, deleteEntry, isFsChangedNotification } from '@/api/fs'
import { CACHE_KEYS, isStale, listCache } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { activeTab } from '@/layout/windowModel'
import { DOC_DRAG_TYPE } from '@/lib/docDrag'
import { copyText } from '@/lib/clipboard'
import { isWithin, joinSegments, sameFolder } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { Button } from '@/components/ui/button'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import { EmptyState } from '@/components/ui/empty-state'
import { IconButton } from '@/components/ui/icon-button'
import { SkeletonList } from '@/components/ui/skeleton'
import { DeleteConfirmDialog } from '@/components/tree/DeleteConfirmDialog'
import { TreeHintRow, TreeRow, TreeRowAction, type TreeInlineEdit } from '@/components/tree/TreeRow'
import { documentDeleteCopy, emptyFolderDeleteCopy, type DeleteConfirmCopy } from '@/components/tree/treeDeleteCopy'
import { compareTreeEntries } from '@/components/tree/treeOrder'
import { type TreeNavRow } from '@/components/tree/treeKeyboard'
import { focusTreeRow, useTreeKeyboard } from '@/components/tree/useTreeKeyboard'
import { isFolderCollapsed, setFolderCollapsed } from './documentFolderFold'
import {
  buildKnowledgeTree,
  folderDeleteBlockReason,
  normalizeFolderPath,
  type FolderNode,
  type KnowledgeTree,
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

// ─── 文档树的扁平行序列 ──────────────────────────────────────────

interface DocFolderRow {
  type: 'folder'
  key: string
  parentKey: string | null
  depth: number
  node: FolderNode
  expanded: boolean
}

interface DocFileRow {
  type: 'doc'
  key: string
  parentKey: string | null
  depth: number
  doc: DocumentSummary
}

type DocBaseNode = DocFolderRow | DocFileRow

type DocRenderNode =
  | DocBaseNode
  | { type: 'createDoc'; key: string; depth: number; folder: string }
  | { type: 'createFolder'; key: string; depth: number; folder: string }
  | { type: 'hint'; key: string; depth: number; tone: 'muted' | 'danger'; text: string }

function flattenKnowledgeTree(tree: KnowledgeTree, root: string, foldVersion: number): DocBaseNode[] {
  // 折叠表在模块级 Map 里，foldVersion 每次写表后递增，让这个 memo 跟着重算
  void foldVersion
  const out: DocBaseNode[] = []
  const walk = (
    folders: readonly FolderNode[],
    docs: readonly DocumentSummary[],
    depth: number,
    parentKey: string | null,
  ): void => {
    const units: Array<
      | { isFolder: true; name: string; folder: FolderNode }
      | { isFolder: false; name: string; doc: DocumentSummary }
    > = [
      ...folders.map((folder) => ({ isFolder: true as const, name: folder.name, folder })),
      ...docs.map((doc) => ({ isFolder: false as const, name: doc.title || '无标题', doc })),
    ]
    units.sort(compareTreeEntries)
    for (const unit of units) {
      if (unit.isFolder) {
        const key = `folder:${unit.folder.path}`
        const expanded = !isFolderCollapsed(root, unit.folder.path)
        out.push({ type: 'folder', key, parentKey, depth, node: unit.folder, expanded })
        if (expanded) walk(unit.folder.children, unit.folder.docs, depth + 1, key)
      } else {
        out.push({ type: 'doc', key: `doc:${unit.doc.doc_id}`, parentKey, depth, doc: unit.doc })
      }
    }
  }
  walk(tree.folders, tree.rootDocs, 0, null)
  return out
}

type DocEditState =
  | { mode: 'createDoc'; folder: string; depth: number; value: string }
  | { mode: 'createFolder'; folder: string; depth: number; value: string }
  | { mode: 'renameDoc'; doc: DocumentSummary; depth: number; value: string }

type DocDeleteTarget =
  | { kind: 'doc'; doc: DocumentSummary }
  | { kind: 'folder'; path: string; name: string }

function rowElement(container: HTMLElement | null, id: string): HTMLElement | null {
  if (container === null) return null
  return (
    [...container.querySelectorAll<HTMLElement>('[data-tree-row-id]')].find(
      (element) => element.dataset['treeRowId'] === id,
    ) ?? null
  )
}

// ─── 文档树内核（右侧面板与左侧工作台区块共用） ─────────────────

export function KnowledgeDocumentTree({
  workspace,
  root,
  compact = false,
  collapsed = false,
  header,
  trailing,
  stickyHeader = false,
}: {
  /** 这份文档树对应知识库的句柄 */
  workspace: string
  /** 它的根目录规范路径：缓存键、标签归属、折叠记录都用它 */
  root: string
  /** 左侧工作台区块里的紧凑版：空态 / 错误 / 加载都收成一行，不占满半屏 */
  compact?: boolean
  /** 紧凑版：所属知识库条目折起时只留标题行，不画树体 */
  collapsed?: boolean
  /** 标题行左侧内容（展开钮/标题）；动作图标并排在同一行右侧 */
  header?: ReactNode
  /** 标题行右侧附加钮（右侧栏的收起钮） */
  trailing?: ReactNode
  /** 标题行吸顶（外层是整栏滚动容器） */
  stickyHeader?: boolean
}) {
  const active = useWindowStore((s) => activeTab(s.panes))
  const [listed, setListed] = useState<{
    key: string | null
    docs: DocumentSummary[]
    folderPaths: string[]
    at: number | null
  }>({ key: null, docs: [], folderPaths: [], at: null })
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const [foldVersion, setFoldVersion] = useState(0)
  const [dropFolder, setDropFolder] = useState<string | null>(null)
  const [draggingDocId, setDraggingDocId] = useState<string | null>(null)
  const [editing, setEditing] = useState<DocEditState | null>(null)
  const [editError, setEditError] = useState<string | null>(null)
  const editInFlight = useRef(false)
  const [deleteTarget, setDeleteTarget] = useState<DocDeleteTarget | null>(null)
  const [deleteBusy, setDeleteBusy] = useState(false)
  const treeRef = useRef<HTMLDivElement>(null)
  const focusAfterRender = useRef<string | null>(null)
  const pendingActiveDoc = useRef<string | null>(null)

  // 换知识库：先拿这个根目录的缓存立刻画（渲染期重置，不产生级联渲染）
  const [seededFor, setSeededFor] = useState<string | null>(null)
  if (seededFor !== root) {
    setSeededFor(root)
    const cached = readCachedTree(root)
    setListed({ key: root, docs: cached.docs, folderPaths: cached.folderPaths, at: cached.at })
    setError(null)
    setNotice(null)
    setDropFolder(null)
    setDraggingDocId(null)
    setEditing(null)
    setEditError(null)
    setDeleteTarget(null)
    setDeleteBusy(false)
  }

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
  const showActions = compact ? !loading && error === null : hasAny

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
    const offOpen = wsClient.onOpen(load)
    const ours = (params: unknown): boolean =>
      knowledgeApi.isDocumentEvent(params) && params.workspace === workspace
    const offs = [
      wsClient.onNotification(knowledgeApi.DOCUMENT_CHANGED, (params) => {
        if (ours(params)) load()
      }),
      wsClient.onNotification(knowledgeApi.DOCUMENT_DELETED, (params) => {
        if (ours(params)) load()
      }),
      wsClient.onNotification(FS_CHANGED, (params) => {
        if (cancelled || !isFsChangedNotification(params)) return
        const touched = [params.path, params.old_path ?? null].filter((path): path is string => path !== null)
        if (touched.some((path) => sameFolder(root, path) || isWithin(root, path))) load()
      }),
    ]
    return () => {
      cancelled = true
      offOpen()
      offs.forEach((off) => off())
    }
  }, [workspace, root, attempt])

  const baseNodes = useMemo(
    () => flattenKnowledgeTree(tree, root, foldVersion),
    [foldVersion, root, tree],
  )

  const navRows: TreeNavRow[] = useMemo(
    () =>
      baseNodes.map((node) =>
        node.type === 'folder'
          ? {
              id: node.key,
              parentId: node.parentKey,
              name: node.node.name,
              isFolder: true,
              expanded: node.expanded,
            }
          : {
              id: node.key,
              parentId: node.parentKey,
              name: node.doc.title || '无标题',
              isFolder: false,
              expanded: false,
            },
      ),
    [baseNodes],
  )

  function refreshList(): void {
    setNotice(null)
    setAttempt((value) => value + 1)
  }

  function retry(): void {
    setError(null)
    setAttempt((value) => value + 1)
  }

  function expandFolderPath(path: string): void {
    if (path === '' || !isFolderCollapsed(root, path)) return
    setFolderCollapsed(root, path, false)
    setFoldVersion((value) => value + 1)
  }

  function setFolderExpanded(path: string, expanded: boolean): void {
    if (isFolderCollapsed(root, path) === !expanded) return
    setFolderCollapsed(root, path, !expanded)
    setFoldVersion((value) => value + 1)
  }

  function collapseAll(): void {
    for (const folderPath of tree.folderPaths) setFolderCollapsed(root, folderPath, true)
    setFoldVersion((value) => value + 1)
  }

  function openDoc(doc: { id: string; title: string }): void {
    useWindowStore.getState().openTab({
      id: doc.id,
      kind: 'note',
      title: doc.title || '无标题',
      documentId: doc.id,
      workspaceRoot: root,
    })
  }

  function finishEditing(focusKey: string | null): void {
    setEditing(null)
    setEditError(null)
    if (focusKey !== null) {
      focusAfterRender.current = focusKey
      requestAnimationFrame(() => {
        if (document.querySelector('[data-slot="dialog-content"]') !== null) return
        focusTreeRow(treeRef, focusKey)
      })
    }
  }

  function cancelEdit(): void {
    if (editing === null) return
    const focusKey =
      editing.mode === 'renameDoc'
        ? `doc:${editing.doc.doc_id}`
        : editing.folder === ''
          ? null
          : `folder:${editing.folder}`
    finishEditing(focusKey)
  }

  async function submitEdit(): Promise<void> {
    const current = editing
    if (current === null || editInFlight.current) return
    const value = current.value.trim()
    if (value === '') {
      setEditError(current.mode === 'renameDoc' ? '标题不能为空' : '名字不能为空')
      return
    }
    if (current.mode === 'renameDoc' && value === (current.doc.title || '无标题')) {
      finishEditing(`doc:${current.doc.doc_id}`)
      return
    }
    editInFlight.current = true
    setEditError(null)
    setNotice(null)
    try {
      if (current.mode === 'renameDoc') {
        await knowledgeApi.renameDocument(workspace, current.doc.doc_id, value, undefined, undefined)
        useWindowStore.getState().retitle(current.doc.doc_id, value)
        finishEditing(`doc:${current.doc.doc_id}`)
        refreshList()
      } else if (current.mode === 'createDoc') {
        const snapshot = await knowledgeApi.createDocument(workspace, value, current.folder)
        finishEditing(null)
        openDoc(snapshot.document)
        refreshList()
      } else {
        const nested = normalizeFolderPath(value)
        if (nested === '') {
          setEditError('文件夹名字不能为空')
          return
        }
        const path = current.folder === '' ? nested : `${current.folder}/${nested}`
        await knowledgeApi.createFolder(workspace, path)
        finishEditing(null)
        refreshList()
        focusAfterRender.current = `folder:${path}`
      }
    } catch (cause: unknown) {
      setEditError(describe(cause))
    } finally {
      editInFlight.current = false
    }
  }

  function beginCreate(kind: 'doc' | 'folder', folder: string): void {
    if (folder !== '') expandFolderPath(folder)
    const folderNode = baseNodes.find((node) => node.type === 'folder' && node.node.path === folder)
    const depth = folder === '' ? 0 : (folderNode?.depth ?? -1) + 1
    setEditError(null)
    setNotice(null)
    setEditing(
      kind === 'doc'
        ? { mode: 'createDoc', folder, depth, value: '' }
        : { mode: 'createFolder', folder, depth, value: '' },
    )
  }

  function beginRenameDoc(doc: DocumentSummary, depth: number): void {
    setEditError(null)
    setNotice(null)
    setEditing({ mode: 'renameDoc', doc, depth, value: doc.title || '无标题' })
  }

  function requestDeleteFolder(node: FolderNode): void {
    const reason = folderDeleteBlockReason(node)
    if (reason !== null) {
      setNotice(reason)
      return
    }
    setNotice(null)
    setDeleteTarget({ kind: 'folder', path: node.path, name: node.name })
  }

  function requestDeleteDoc(doc: DocumentSummary): void {
    setNotice(null)
    setDeleteTarget({ kind: 'doc', doc })
  }

  function moveDoc(doc: DocumentSummary, folder: string): void {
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

  function confirmDelete(): void {
    if (deleteTarget === null || deleteBusy) return
    const deleteKey =
      deleteTarget.kind === 'doc' ? `doc:${deleteTarget.doc.doc_id}` : `folder:${deleteTarget.path}`
    const index = navRows.findIndex((row) => row.id === deleteKey)
    const nextKey = navRows[index + 1]?.id ?? navRows[index - 1]?.id ?? null
    setDeleteBusy(true)
    if (deleteTarget.kind === 'folder') {
      const path = deleteTarget.path
      void knowledgeApi
        .deleteFolder(workspace, path)
        .then(() => {
          setDeleteBusy(false)
          setDeleteTarget(null)
          setNotice(null)
          if (nextKey !== null) focusAfterRender.current = nextKey
          refreshList()
        })
        .catch((cause: unknown) => {
          setDeleteBusy(false)
          setDeleteTarget(null)
          setNotice(`删除文件夹失败：${describe(cause)}`)
        })
      return
    }
    const absolute = joinSegments(
      root,
      deleteTarget.doc.path.split('/').filter((segment) => segment !== ''),
    )
    void deleteEntry(absolute)
      .then(() => {
        setDeleteBusy(false)
        setDeleteTarget(null)
        setNotice(null)
        if (nextKey !== null) focusAfterRender.current = nextKey
        refreshList()
      })
      .catch((cause: unknown) => {
        setDeleteBusy(false)
        setDeleteTarget(null)
        setNotice(`删除文档失败：${describe(cause)}`)
      })
  }

  function dropTarget(folder: string) {
    return {
      onDragOver: (event: DragEvent<HTMLDivElement>) => {
        if (!event.dataTransfer.types.includes(DOC_DRAG_TYPE)) return
        event.preventDefault()
        event.stopPropagation()
        event.dataTransfer.dropEffect = 'move'
        setDropFolder(folder)
      },
      onDragLeave: (event: DragEvent<HTMLDivElement>) => {
        const next = event.relatedTarget
        if (next instanceof Node && event.currentTarget.contains(next)) return
        setDropFolder((held) => (held === folder ? null : held))
      },
      onDrop: (event: DragEvent<HTMLDivElement>) => {
        if (!event.dataTransfer.types.includes(DOC_DRAG_TYPE)) return
        event.preventDefault()
        event.stopPropagation()
        setDropFolder(null)
        setDraggingDocId(null)
        const docId = event.dataTransfer.getData(DOC_DRAG_TYPE)
        const doc = docs.find((item) => item.doc_id === docId)
        if (doc !== undefined) moveDoc(doc, folder)
      },
    }
  }

  function toggleRow(id: string, expand?: boolean): void {
    if (id.startsWith('folder:')) {
      const path = id.slice('folder:'.length)
      setFolderExpanded(path, expand ?? isFolderCollapsed(root, path))
      return
    }
    const docId = id.slice('doc:'.length)
    const doc = docs.find((item) => item.doc_id === docId)
    if (doc !== undefined) openDoc({ id: doc.doc_id, title: doc.title })
  }

  function renameRow(id: string): void {
    if (id.startsWith('folder:')) {
      setNotice('文件夹暂不支持重命名')
      return
    }
    const docId = id.slice('doc:'.length)
    const node = baseNodes.find((row) => row.key === id)
    const doc = docs.find((item) => item.doc_id === docId)
    if (doc !== undefined) beginRenameDoc(doc, node?.depth ?? 0)
  }

  function deleteRow(id: string): void {
    if (id.startsWith('folder:')) {
      const path = id.slice('folder:'.length)
      const node = tree.folderPaths.includes(path)
        ? baseNodes.find((row) => row.type === 'folder' && row.node.path === path)
        : undefined
      if (node !== undefined && node.type === 'folder') requestDeleteFolder(node.node)
      return
    }
    const docId = id.slice('doc:'.length)
    const doc = docs.find((item) => item.doc_id === docId)
    if (doc !== undefined) requestDeleteDoc(doc)
  }

  const keyboard = useTreeKeyboard({
    rows: navRows,
    container: treeRef,
    editing: editing !== null,
    onToggle: toggleRow,
    onRename: renameRow,
    onDelete: deleteRow,
  })
  const { selectedId, setSelectedId } = keyboard

  const activeDocKey =
    active !== null && active.kind === 'note' && active.documentId !== undefined
      ? `doc:${active.documentId}`
      : null

  useEffect(() => {
    pendingActiveDoc.current = activeDocKey
  }, [activeDocKey, root])

  useEffect(() => {
    const pending = pendingActiveDoc.current
    if (pending === null) return
    if (navRows.some((row) => row.id === pending)) {
      setSelectedId(pending)
      pendingActiveDoc.current = null
    }
  }, [activeDocKey, navRows, setSelectedId])

  useEffect(() => {
    const id = focusAfterRender.current
    if (id === null) return
    if (focusTreeRow(treeRef, id)) focusAfterRender.current = null
  })

  const renderNodes = useMemo<DocRenderNode[]>(() => {
    let nodes: DocRenderNode[] = baseNodes.map((node) => ({ ...node }))
    let targetKey: string | null = null
    if (editing?.mode === 'createDoc') {
      const createNode: DocRenderNode = {
        type: 'createDoc',
        key: `create-doc:${editing.folder}`,
        depth: editing.depth,
        folder: editing.folder,
      }
      targetKey = createNode.key
      if (editing.folder === '') {
        nodes = [createNode, ...nodes]
      } else {
        const index = nodes.findIndex((node) => node.key === `folder:${editing.folder}`)
        nodes = index < 0 ? [createNode, ...nodes] : [...nodes.slice(0, index + 1), createNode, ...nodes.slice(index + 1)]
      }
    } else if (editing?.mode === 'createFolder') {
      const createNode: DocRenderNode = {
        type: 'createFolder',
        key: `create-folder:${editing.folder}`,
        depth: editing.depth,
        folder: editing.folder,
      }
      targetKey = createNode.key
      if (editing.folder === '') {
        nodes = [createNode, ...nodes]
      } else {
        const index = nodes.findIndex((node) => node.key === `folder:${editing.folder}`)
        nodes = index < 0 ? [createNode, ...nodes] : [...nodes.slice(0, index + 1), createNode, ...nodes.slice(index + 1)]
      }
    } else if (editing?.mode === 'renameDoc') {
      targetKey = `doc:${editing.doc.doc_id}`
    }
    if (editError !== null && editing !== null && targetKey !== null) {
      const index = nodes.findIndex((node) => node.key === targetKey)
      const hint: DocRenderNode = {
        type: 'hint',
        key: `edit-error:${targetKey}`,
        depth: editing.depth,
        tone: 'danger',
        text: editError,
      }
      if (index >= 0) nodes = [...nodes.slice(0, index + 1), hint, ...nodes.slice(index + 1)]
      else nodes = [...nodes, hint]
    }
    return nodes
  }, [baseNodes, editError, editing])

  function handleMenuOpenChange(open: boolean, returnTo: string): void {
    if (open) return
    requestAnimationFrame(() => {
      if (document.querySelector('[data-slot="dialog-content"]') !== null) return
      const activeElement = document.activeElement
      if (activeElement instanceof HTMLInputElement || activeElement instanceof HTMLTextAreaElement) return
      focusTreeRow(treeRef, returnTo)
    })
  }

  const folderActions = (node: FolderNode): ReactNode => {
    const reason = folderDeleteBlockReason(node)
    return (
      <>
        <TreeRowAction
          label={`在「${node.path}」下新建文档`}
          title="新建文档"
          onClick={() => beginCreate('doc', node.path)}
        >
          <FilePlus aria-hidden="true" />
        </TreeRowAction>
        <TreeRowAction
          label={`删除文件夹「${node.path}」`}
          title={reason ?? '删除空文件夹'}
          onClick={() => requestDeleteFolder(node)}
        >
          <Trash2 aria-hidden="true" />
        </TreeRowAction>
      </>
    )
  }

  function renderFolder(node: DocFolderRow): ReactNode {
    const expanded = node.expanded
    const row = (
      <TreeRow
        rowId={node.key}
        name={node.node.name}
        kind="folder"
        depth={node.depth}
        expanded={expanded}
        selected={selectedId === node.key}
        tabIndex={keyboard.selectedId === node.key ? 0 : -1}
        dropTarget={dropFolder === node.node.path}
        actions={folderActions(node.node)}
        data-folder-path={node.node.path}
        data-folder-expanded={String(expanded)}
        onContextMenu={() => setSelectedId(node.key)}
        onActivate={() => {
          setSelectedId(node.key)
          setFolderExpanded(node.node.path, !expanded)
        }}
        {...dropTarget(node.node.path)}
      />
    )
    return (
      <ContextMenu key={node.key} onOpenChange={(open) => handleMenuOpenChange(open, node.key)}>
        <ContextMenuTrigger render={row} />
        <ContextMenuContent className="w-48">
          <ContextMenuItem onClick={() => beginCreate('doc', node.node.path)}>
            <FilePlus aria-hidden="true" /> 新建文档
          </ContextMenuItem>
          <ContextMenuItem onClick={() => beginCreate('folder', node.node.path)}>
            <FolderPlus aria-hidden="true" /> 新建文件夹
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem disabled title="文件夹重命名暂不支持">
            <Pencil aria-hidden="true" /> 重命名
            <ContextMenuShortcut>F2</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem className="text-danger" onClick={() => requestDeleteFolder(node.node)}>
            <Trash2 aria-hidden="true" /> 删除
            <ContextMenuShortcut>Delete</ContextMenuShortcut>
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    )
  }

  function renderDoc(node: DocFileRow): ReactNode {
    const doc = node.doc
    const isEditing =
      editing !== null && editing.mode === 'renameDoc' && editing.doc.doc_id === doc.doc_id
    const row = (
      <TreeRow
        rowId={node.key}
        name={doc.title || '无标题'}
        kind="doc"
        depth={node.depth}
        selected={selectedId === node.key}
        tabIndex={keyboard.selectedId === node.key ? 0 : -1}
        dragging={draggingDocId === doc.doc_id}
        editing={isEditing && editing !== null ? editInputFor(editing) : null}
        data-doc-id={doc.doc_id}
        onContextMenu={() => setSelectedId(node.key)}
        onActivate={() => {
          setSelectedId(node.key)
          openDoc({ id: doc.doc_id, title: doc.title })
        }}
        draggable
        onDragStart={(event) => {
          event.dataTransfer.setData(DOC_DRAG_TYPE, doc.doc_id)
          event.dataTransfer.effectAllowed = 'move'
          setDraggingDocId(doc.doc_id)
        }}
        onDragEnd={() => {
          setDraggingDocId(null)
          setDropFolder(null)
        }}
      />
    )
    const folder = normalizeFolderPath(doc.folder)
    return (
      <ContextMenu key={node.key} onOpenChange={(open) => handleMenuOpenChange(open, node.key)}>
        <ContextMenuTrigger render={row} />
        <ContextMenuContent className="w-48">
          <ContextMenuItem onClick={() => beginCreate('doc', folder)}>
            <FilePlus aria-hidden="true" /> 新建文档
          </ContextMenuItem>
          <ContextMenuItem onClick={() => beginCreate('folder', folder)}>
            <FolderPlus aria-hidden="true" /> 新建文件夹
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => beginRenameDoc(doc, node.depth)}>
            <Pencil aria-hidden="true" /> 重命名
            <ContextMenuShortcut>F2</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem className="text-danger" onClick={() => requestDeleteDoc(doc)}>
            <Trash2 aria-hidden="true" /> 删除
            <ContextMenuShortcut>Delete</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => copyText(`wem://block/${doc.doc_id}`)}>
            <Link2 aria-hidden="true" /> 复制链接
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    )
  }

  let deleteCopy: DeleteConfirmCopy | null = null
  if (deleteTarget !== null) {
    deleteCopy =
      deleteTarget.kind === 'doc'
        ? documentDeleteCopy(deleteTarget.doc.title || '无标题')
        : emptyFolderDeleteCopy(deleteTarget.name)
  }
  const deleteFocusKey =
    deleteTarget === null
      ? null
      : deleteTarget.kind === 'doc'
        ? `doc:${deleteTarget.doc.doc_id}`
        : `folder:${deleteTarget.path}`

  const editInputFor = (current: DocEditState): TreeInlineEdit => ({
    value: current.value,
    placeholder:
      current.mode === 'createDoc'
        ? '文档标题'
        : current.mode === 'createFolder'
          ? '文件夹名'
          : current.doc.title || '无标题',
    ariaLabel:
      current.mode === 'createDoc'
        ? '新建文档标题'
        : current.mode === 'createFolder'
          ? '新建文件夹名'
          : `重命名 ${current.doc.title || '无标题'}`,
    selectStem: current.mode === 'renameDoc',
    onChange: (value) => {
      setEditing((previous) => (previous === null ? previous : { ...previous, value }))
      setEditError(null)
    },
    onCommit: () => void submitEdit(),
    onCancel: cancelEdit,
  })

  let body: ReactNode
  if (loading) {
    body = showSkeleton ? <SkeletonList rows={compact ? 2 : 5} className="p-2" /> : null
  } else if (error !== null && !hasAny) {
    body = compact ? (
      <div className="flex items-center gap-2 px-2 py-1 text-xs text-danger">
        <span className="min-w-0 flex-1 truncate" title={error}>
          列不出文档：{error}
        </span>
        <IconButton aria-label="重试列出文档" title="重试" className="shrink-0 text-danger" onClick={retry}>
          <RefreshCw aria-hidden="true" />
        </IconButton>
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
  } else if (!hasAny && editing === null) {
    body = compact ? (
      <div {...dropTarget('')} className={`flex flex-col rounded-md ${dropFolder === '' ? 'ring-2 ring-inset ring-ring' : ''}`}>
        <p className="px-2 py-1 text-xs leading-relaxed text-muted-foreground">还没有文档</p>
      </div>
    ) : (
      <div {...dropTarget('')} className={`flex flex-1 flex-col rounded-md ${dropFolder === '' ? 'ring-2 ring-inset ring-ring' : ''}`}>
        <EmptyState
          icon={BookOpen}
          title="知识库里还没有文档"
          hint="点上面的按钮新建一篇或一个文件夹。"
          action={
            <div className="flex flex-wrap items-center justify-center gap-2">
              <Button size="sm" onClick={() => beginCreate('doc', '')}>
                <FilePlus /> 新建文档
              </Button>
              <IconButton aria-label="新建文件夹" title="新建文件夹" onClick={() => beginCreate('folder', '')}>
                <FolderPlus aria-hidden="true" />
              </IconButton>
            </div>
          }
        />
      </div>
    )
  } else {
    body = (
      <div
        {...dropTarget('')}
        className={`rounded-md ${dropFolder === '' ? 'ring-2 ring-inset ring-ring' : ''} ${stale ? 'opacity-60' : ''}`}
        title={stale ? '这是缓存的旧列表，正在更新' : undefined}
      >
        <div
          ref={treeRef}
          role="tree"
          aria-label="文档树"
          onKeyDown={keyboard.onKeyDown}
          className="flex flex-col"
        >
          {renderNodes.map((node) => {
            if (node.type === 'folder') return renderFolder(node)
            if (node.type === 'doc') return renderDoc(node)
            if (node.type === 'hint') {
              return (
                <TreeHintRow key={node.key} depth={node.depth} tone={node.tone} title={node.text}>
                  {node.text}
                </TreeHintRow>
              )
            }
            if (node.type === 'createDoc') {
              return (
                <TreeRow
                  key={node.key}
                  rowId={node.key}
                  name=""
                  kind="doc"
                  depth={node.depth}
                  tabIndex={-1}
                  editing={editing !== null ? editInputFor(editing) : null}
                />
              )
            }
            return (
              <TreeRow
                key={node.key}
                rowId={node.key}
                name=""
                kind="folder"
                depth={node.depth}
                tabIndex={-1}
                editing={editing !== null ? editInputFor(editing) : null}
              />
            )
          })}
        </div>
      </div>
    )
  }

  const treeActions = (
    <div className="flex shrink-0 items-center gap-1">
      <IconButton aria-label="新建文档" title="新建文档" onClick={() => beginCreate('doc', '')}>
        <FilePlus aria-hidden="true" />
      </IconButton>
      <IconButton aria-label="新建文件夹" title="新建文件夹" onClick={() => beginCreate('folder', '')}>
        <FolderPlus aria-hidden="true" />
      </IconButton>
      <IconButton aria-label="刷新" title="刷新文档树" onClick={refreshList}>
        <RefreshCw aria-hidden="true" />
      </IconButton>
      <IconButton aria-label="全部折叠" title="全部折叠" onClick={collapseAll}>
        <ChevronsUp aria-hidden="true" />
      </IconButton>
    </div>
  )

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {header !== undefined && (
        <div
          className={`flex shrink-0 items-center gap-1 ${
            compact ? 'h-8' : `h-9 px-2${stickyHeader ? ' sticky top-0 z-10 bg-surface' : ''}`
          }`}
        >
          <div className="flex min-w-0 flex-1 items-center">{header}</div>
          {showActions && treeActions}
          {trailing}
        </div>
      )}
      {!collapsed && (
        <div className={compact ? 'ml-3' : 'flex min-h-0 flex-1 flex-col'}>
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
              <IconButton aria-label="重试列出文档" title="重试" className="shrink-0 text-danger" onClick={retry}>
                <RefreshCw aria-hidden="true" />
              </IconButton>
            </div>
          )}
          {body}
        </div>
      )}
      {deleteTarget !== null && deleteCopy !== null && (
        <DeleteConfirmDialog
          copy={deleteCopy}
          busy={deleteBusy}
          finalFocus={() => rowElement(treeRef.current, deleteFocusKey ?? '')}
          onConfirm={confirmDelete}
          onCancel={() => setDeleteTarget(null)}
        />
      )}
    </div>
  )
}

// ─── 右侧知识库视图：只显示全局知识库 ───────────────────────────

export function DocumentTree() {
  const personalDir = useFolderStore((s) => s.personalDir)
  const globalBase = useWorkspaceStore((s) => s.list.find((base) => base.scope.kind === 'global') ?? null)
  const openError = useWorkspaceStore((s) => s.error)
  const waitingGlobal = globalBase === null && openError === null && personalDir !== ''
  const showSkeleton = useDelayed(waitingGlobal)
  const title = globalBase !== null && globalBase.name !== '' ? globalBase.name : '知识库'
  const titleNode = (
    <span className="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground">{title}</span>
  )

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
    return (
      <KnowledgeDocumentTree
        workspace={globalBase.id}
        root={globalBase.root}
        header={titleNode}
        stickyHeader
      />
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="sticky top-0 z-10 flex h-9 shrink-0 items-center gap-1 bg-surface px-2">
        {titleNode}
      </div>
      {body}
    </div>
  )
}