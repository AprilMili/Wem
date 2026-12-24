/**
 * FileTree — 工作台侧边栏「文件」视图：这个工作台（= 一个文件夹）的文件树
 *
 * 数据全部走 daemon 的 fs.*（按文件夹一层层拉，展开才拉）：渲染进程不碰本地文件系统。
 * 显示、键盘、右键菜单与就地改名/新建和文档树共用 components/tree 那一套；这里负责
 * 文件自己的懒加载、展开表、拖动移动、新建/改名/删除调用与 fs.changed 刷新。
 *
 * 外部工具改盘没有磁盘监听，列表只跟 fs.* RPC 的 fs.changed 更新；git 之类的改动靠头部刷新钮。
 */

import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type DragEvent,
  type ReactNode,
} from 'react'
import {
  ChevronsUp,
  Copy,
  ExternalLink,
  FilePlus,
  FolderPlus,
  FolderOpen,
  FolderTree,
  LocateFixed,
  Pencil,
  RefreshCw,
  SquareTerminal,
  Trash2,
} from 'lucide-react'
import {
  FS_CHANGED,
  canOpenWithSystem,
  createEntry,
  deleteEntry,
  isElectron,
  isFsChangedNotification,
  openWithSystem,
  renameEntry,
  type DirectoryEntryView,
  type FsCreateKind,
} from '@/api/fs'
import { isBinaryPath } from '@/api/fileKind'
import { isStale } from '@/api/listCache'
import { wsClient } from '@/api/wsClient'
import { useDelayed } from '@/hooks/useDelayed'
import { activeTab } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { copyText } from '@/lib/clipboard'
import { isWithin, joinSegments, parentDir, relativeSegments, sameFolder } from '@/lib/paths'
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
import { Skeleton, SkeletonList } from '@/components/ui/skeleton'
import { DeleteConfirmDialog } from '@/components/tree/DeleteConfirmDialog'
import { TreeHintRow, TreeRow, type TreeInlineEdit } from '@/components/tree/TreeRow'
import { fileDeleteCopy, type DeleteConfirmCopy } from '@/components/tree/treeDeleteCopy'
import { type TreeNavRow } from '@/components/tree/treeKeyboard'
import { focusTreeRow, useTreeKeyboard } from '@/components/tree/useTreeKeyboard'
import { openPathAsTab } from './openPathTab'
import { isTerminalAvailable, openTerminalTab } from '@/components/terminal/openTerminalTab'
import { visibleFileEntries } from './fileTreeFilter'
import { FILE_DRAG_TYPE, relativeDisplayPath, resolveFileMove } from './fileTreeMove'
import { buildFileDisplayNodes } from './fileTreeRows'
import { useFileListings } from './useFileListings'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { basesInWorkbench } from '@/stores/knowledgeBases'
import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'

const NOTICE_MS = 4000

/** 展开过的目录（按文件夹分）：卸载/刷新后在本次会话里还记得 */
const expandedByFolder = new Map<string, Set<string>>()
/** 每个文件夹的滚动位置 */
const scrollByFolder = new Map<string, number>()

function expandedSet(folder: string): Set<string> {
  let set = expandedByFolder.get(folder)
  if (set === undefined) {
    set = new Set()
    expandedByFolder.set(folder, set)
  }
  return set
}

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

// ─── 树外入口：面包屑点文件夹 / 标签菜单定位 → 展开到它并滚到可见 ─────
// 面包屑在窗口区，文件树在左侧栏：两处不互相引用，靠这份模块级的最小通知连起来。

let revealNonce = 0
let pendingReveal: { folder: string; path: string; focus: boolean } | null = null
const revealListeners = new Set<() => void>()

/** 在文件树里展开到 path（绝对路径）并滚到可见；focus 为真时同时选中并聚焦那一行 */
export function revealFolderInFileTree(folder: string, path: string, options?: { focus?: boolean }): void {
  const relative = relativeSegments(folder, path)
  if (relative === null) return
  const set = expandedSet(folder)
  for (let index = 0; index < relative.length; index++) {
    set.add(joinSegments(folder, relative.slice(0, index + 1)))
  }
  pendingReveal = { folder, path, focus: options?.focus === true }
  revealNonce += 1
  for (const listener of revealListeners) listener()
}

function subscribeReveal(listener: () => void): () => void {
  revealListeners.add(listener)
  return () => {
    revealListeners.delete(listener)
  }
}

function revealSnapshot(): number {
  return revealNonce
}

/** 改一个目录名或移动目录后，把展开表里旧路径及其子目录迁到新路径下 */
function migrateExpansions(folder: string, oldPath: string, newPath: string): void {
  const set = expandedSet(folder)
  for (const path of [...set]) {
    if (!sameFolder(path, oldPath) && !isWithin(oldPath, path)) continue
    set.delete(path)
    const relative = relativeSegments(oldPath, path)
    if (relative !== null) set.add(joinSegments(newPath, relative))
  }
}

function forgetExpansions(folder: string, path: string): void {
  const set = expandedSet(folder)
  for (const candidate of [...set]) {
    if (sameFolder(candidate, path) || isWithin(path, candidate)) set.delete(candidate)
  }
}

function FileLoadingHint({ depth }: { depth: number }) {
  const show = useDelayed(true)
  if (!show) return null
  return (
    <TreeHintRow depth={depth}>
      <Skeleton className="h-3 w-28" />
    </TreeHintRow>
  )
}

type FileEditState =
  | { mode: 'create'; kind: FsCreateKind; parentPath: string; depth: number; value: string }
  | { mode: 'rename'; path: string; isDirectory: boolean; value: string }

type RenderNode =
  | { type: 'entry'; key: string; entry: DirectoryEntryView; depth: number; expanded: boolean }
  | { type: 'hint'; key: string; depth: number; tone: 'muted' | 'danger'; text: string; loading?: boolean; folderPath?: string }
  | { type: 'create'; key: string; depth: number; kind: FsCreateKind; parentPath: string }

function findRowElement(container: HTMLElement | null, id: string): HTMLElement | null {
  if (container === null) return null
  const row = [...container.querySelectorAll<HTMLElement>('[data-tree-row-id]')].find(
    (element) => element.dataset['treeRowId'] === id,
  )
  return row ?? null
}

export function FileTree() {
  const folder = useFolderStore((s) => s.dir)
  const openError = useWorkspaceStore((s) => s.error)
  const bases = useWorkspaceStore((s) => s.list)
  const hiddenRoots = useMemo(
    () => basesInWorkbench(bases, folder).map((base) => base.root),
    [bases, folder],
  )
  const tabs = useWindowStore((s) => s.panes.tabs)
  const active = useWindowStore((s) => activeTab(s.panes))
  const activePath = active?.filePath

  const { states, loadDir, forgetUnder } = useFileListings(folder)
  const listingRef = useRef({ load: loadDir, forget: forgetUnder })
  listingRef.current = { load: loadDir, forget: forgetUnder }

  const [expanded, setExpandedState] = useState<Set<string>>(() =>
    folder === null ? new Set() : new Set(expandedSet(folder)),
  )
  const [expandedFor, setExpandedFor] = useState<string | null>(folder)
  if (expandedFor !== folder) {
    setExpandedFor(folder)
    setExpandedState(folder === null ? new Set() : new Set(expandedSet(folder)))
  }

  const [editing, setEditing] = useState<FileEditState | null>(null)
  const [editError, setEditError] = useState<string | null>(null)
  const editInFlight = useRef(false)
  const [deleteTarget, setDeleteTarget] = useState<{ path: string; name: string; isDirectory: boolean } | null>(null)
  const [deleteBusy, setDeleteBusy] = useState(false)
  const [draggingPath, setDraggingPath] = useState<string | null>(null)
  const [dropTargetPath, setDropTargetPath] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [terminalError, setTerminalError] = useState<string | null>(null)
  const scrollRef = useRef<HTMLDivElement>(null)
  const treeRef = useRef<HTMLDivElement>(null)
  const focusAfterRender = useRef<string | null>(null)
  const keyboardRef = useRef<{ setSelectedId(id: string | null): void } | null>(null)
  const pendingActiveRef = useRef<string | null>(null)
  const folderRef = useRef(folder)
  folderRef.current = folder

  const rootState = folder === null ? undefined : states[folder]
  const stale = rootState?.at != null && isStale(rootState.at)
  const loading = folder !== null && rootState?.listing == null && rootState?.error == null
  const showSkeleton = useDelayed(loading)

  const revealTick = useSyncExternalStore(subscribeReveal, revealSnapshot)

  const refreshAll = useCallback(() => {
    const current = folderRef.current
    if (current === null) return
    const paths = new Set<string>([current, ...expandedSet(current)])
    for (const path of paths) void listingRef.current.load(path, false)
  }, [])
  const refreshAllRef = useRef(refreshAll)
  refreshAllRef.current = refreshAll

  // 换文件夹：复位编辑态、读根缓存并拉根；连上 WS / fs.changed 都刷新包含该路径的树
  useEffect(() => {
    if (folder === null) return
    let cancelled = false
    setEditing(null)
    setEditError(null)
    setDeleteTarget(null)
    setActionError(null)
    setTerminalError(null)
    setDraggingPath(null)
    setDropTargetPath(null)
    void listingRef.current.load(folder, true)
    for (const path of expandedSet(folder)) void listingRef.current.load(path, true)
    const offOpen = wsClient.onOpen(() => {
      if (!cancelled) refreshAllRef.current()
    })
    const offChanged = wsClient.onNotification(FS_CHANGED, (params) => {
      if (cancelled || !isFsChangedNotification(params)) return
      const touched = [params.path, params.old_path ?? null].filter((path): path is string => path !== null)
      if (!touched.some((path) => sameFolder(folder, path) || isWithin(folder, path))) return
      if (params.kind !== 'created' && typeof params.old_path === 'string') {
        if (params.kind === 'renamed') {
          migrateExpansions(folder, params.old_path, params.path)
          listingRef.current.forget(params.old_path)
        } else {
          forgetExpansions(folder, params.old_path)
          listingRef.current.forget(params.old_path)
        }
        setExpandedState(new Set(expandedSet(folder)))
      }
      refreshAllRef.current()
    })
    return () => {
      cancelled = true
      offOpen()
      offChanged()
    }
  }, [folder])

  // 展开表里有、列表里还没拉过的目录（切视图回来 / 面包屑展开祖先）按缓存先拉
  useEffect(() => {
    if (folder === null) return
    for (const path of expanded) {
      if (path !== folder && states[path] === undefined) void loadDir(path, true)
    }
  }, [expanded, folder, loadDir, states])

  // 外部（面包屑 / 定位钮）把路径加进模块级展开表后同步到本组件
  useEffect(() => {
    if (folder === null || revealTick === 0) return
    setExpandedState(new Set(expandedSet(folder)))
  }, [folder, revealTick])

  useEffect(() => {
    if (notice === null) return
    const timer = setTimeout(() => setNotice(null), NOTICE_MS)
    return () => clearTimeout(timer)
  }, [notice])

  // 面包屑求展开：等祖先逐层把目录拉回来、目标行出现，再滚进树自己的视野
  useEffect(() => {
    const target = pendingReveal
    if (target === null || folder === null || revealTick === 0) return
    if (!sameFolder(target.folder, folder)) return
    const deadline = performance.now() + 4000
    let frame = 0
    const tick = (): void => {
      const tree = scrollRef.current
      if (tree === null) return
      if (sameFolder(target.path, folder)) {
        tree.scrollTop = 0
        if (target.focus) focusTreeRow(treeRef, folder)
        pendingReveal = null
        return
      }
      const row = [...tree.querySelectorAll<HTMLElement>('[data-tree-path]')].find((element) =>
        sameFolder(element.dataset['treePath'] ?? '', target.path),
      )
      if (row !== undefined) {
        const box = tree.getBoundingClientRect()
        const rect = row.getBoundingClientRect()
        if (rect.top < box.top) tree.scrollTop -= box.top - rect.top + 8
        else if (rect.bottom > box.bottom) tree.scrollTop += rect.bottom - box.bottom + 8
        if (target.focus) {
          keyboardRef.current?.setSelectedId(target.path)
          focusTreeRow(treeRef, target.path)
        }
        pendingReveal = null
        return
      }
      if (performance.now() < deadline) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [folder, revealTick])

  // 换文件夹或数据到了：恢复这个文件夹上次的滚动位置
  useEffect(() => {
    const element = scrollRef.current
    if (element === null || folder === null) return
    element.scrollTop = scrollByFolder.get(folder) ?? 0
  }, [folder, rootState?.listing])

  const baseNodes = useMemo(
    () =>
      folder === null
        ? []
        : buildFileDisplayNodes({ folder, states, expanded, hiddenRoots }),
    [expanded, folder, hiddenRoots, states],
  )

  const entryByPath = useMemo(() => {
    const map = new Map<string, { entry: DirectoryEntryView; depth: number; expanded: boolean }>()
    for (const node of baseNodes) {
      if (node.type === 'entry') map.set(node.entry.path, { entry: node.entry, depth: node.depth, expanded: node.expanded })
    }
    return map
  }, [baseNodes])

  const navRows: TreeNavRow[] = useMemo(
    () =>
      baseNodes.flatMap((node) =>
        node.type === 'entry'
          ? [
              {
                id: node.entry.path,
                parentId: node.depth === 0 ? null : parentDir(node.entry.path),
                name: node.entry.name,
                isFolder: node.entry.is_directory,
                expanded: node.expanded,
              },
            ]
          : [],
      ),
    [baseNodes],
  )

  const openPathSet = useMemo(() => {
    const set = new Set<string>()
    for (const tab of Object.values(tabs)) {
      if (tab.filePath !== undefined) set.add(tab.filePath.toLowerCase())
    }
    return set
  }, [tabs])

  const expandFolder = useCallback(
    (path: string): void => {
      const current = folderRef.current
      if (current === null) return
      const set = expandedSet(current)
      if (set.has(path)) return
      set.add(path)
      setExpandedState(new Set(set))
      void listingRef.current.load(path, true)
    },
    [],
  )

  const toggleNode = useCallback(
    (id: string, expand?: boolean): void => {
      const current = folderRef.current
      if (current === null) return
      const found = entryByPath.get(id)
      if (found === undefined) return
      const { entry } = found
      if (!entry.is_directory) {
        void openPathAsTab(entry.path).then((opened) => {
          if (!opened) setNotice(entry.name)
        })
        return
      }
      const currentlyExpanded = expandedSet(current).has(entry.path)
      const next = expand ?? !currentlyExpanded
      if (next === currentlyExpanded) return
      const set = expandedSet(current)
      if (next) set.add(entry.path)
      else set.delete(entry.path)
      setExpandedState(new Set(set))
      if (next) void listingRef.current.load(entry.path, true)
    },
    [entryByPath],
  )

  const finishEditing = useCallback((focusId: string | null): void => {
    setEditing(null)
    setEditError(null)
    if (focusId !== null) {
      focusAfterRender.current = focusId
      requestAnimationFrame(() => {
        if (document.querySelector('[data-slot="dialog-content"]') !== null) return
        focusTreeRow(treeRef, focusId)
      })
    }
  }, [])

  const cancelEdit = useCallback((): void => {
    if (editing === null) return
    const focusId =
      editing.mode === 'rename'
        ? editing.path
        : editing.parentPath === folderRef.current
          ? null
          : editing.parentPath
    finishEditing(focusId)
  }, [editing, finishEditing])

  const submitEdit = useCallback(async (): Promise<void> => {
    const current = editing
    const currentFolder = folderRef.current
    if (current === null || currentFolder === null || editInFlight.current) return
    const name = current.value.trim()
    if (name === '') {
      setEditError('名字不能为空')
      return
    }
    if (/[\\/]/.test(name)) {
      setEditError('名字不能包含斜杠')
      return
    }
    if (current.mode === 'rename') {
      const original = current.path.slice(
        Math.max(current.path.lastIndexOf('\\'), current.path.lastIndexOf('/')) + 1,
      )
      if (name === original) {
        finishEditing(current.path)
        return
      }
    }
    const newPath =
      current.mode === 'create'
        ? joinSegments(current.parentPath, [name])
        : joinSegments(parentDir(current.path), [name])
    editInFlight.current = true
    setEditError(null)
    try {
      if (current.mode === 'create') {
        const result = await createEntry(newPath, current.kind)
        finishEditing(null)
        setActionError(null)
        focusAfterRender.current = result.path || newPath
        requestAnimationFrame(() => focusTreeRow(treeRef, result.path || newPath))
        await listingRef.current.load(current.parentPath, false)
      } else {
        const result = await renameEntry(current.path, newPath)
        if (current.isDirectory) {
          migrateExpansions(currentFolder, current.path, result.path || newPath)
          listingRef.current.forget(current.path)
        }
        finishEditing(result.path || newPath)
        setActionError(null)
        setExpandedState(new Set(expandedSet(currentFolder)))
        refreshAllRef.current()
      }
    } catch (cause: unknown) {
      setEditError(describe(cause))
    } finally {
      editInFlight.current = false
    }
  }, [editing, finishEditing])

  const beginCreate = useCallback(
    (kind: FsCreateKind, parentPath?: string): void => {
      const current = folderRef.current
      if (current === null) return
      const parent = parentPath ?? current
      if (parent !== current) expandFolder(parent)
      const parentNode = [...entryByPath.values()].find((value) => sameFolder(value.entry.path, parent))
      const depth = parent === current ? 0 : (parentNode?.depth ?? -1) + 1
      setEditError(null)
      setActionError(null)
      setEditing({ mode: 'create', kind, parentPath: parent, depth, value: '' })
    },
    [entryByPath, expandFolder],
  )

  const beginRename = useCallback(
    (id: string): void => {
      const found = entryByPath.get(id)
      if (found === undefined) return
      setEditError(null)
      setActionError(null)
      setEditing({
        mode: 'rename',
        path: found.entry.path,
        isDirectory: found.entry.is_directory,
        value: found.entry.name,
      })
    },
    [entryByPath],
  )

  const requestDelete = useCallback(
    (id: string): void => {
      const found = entryByPath.get(id)
      if (found === undefined) return
      setEditError(null)
      setActionError(null)
      setDeleteTarget({
        path: found.entry.path,
        name: found.entry.name,
        isDirectory: found.entry.is_directory,
      })
    },
    [entryByPath],
  )

  const keyboard = useTreeKeyboard({
    rows: navRows,
    container: treeRef,
    editing: editing !== null,
    onToggle: toggleNode,
    onRename: beginRename,
    onDelete: requestDelete,
  })
  keyboardRef.current = keyboard
  const { selectedId, setSelectedId } = keyboard

  // 打开中的文件标签在树里高亮：激活标签变了就把它选上（不在树里就不动）
  useEffect(() => {
    pendingActiveRef.current = activePath ?? null
  }, [activePath, folder])

  useEffect(() => {
    const pending = pendingActiveRef.current
    if (pending === null || folder === null) return
    if (relativeSegments(folder, pending) === null) {
      pendingActiveRef.current = null
      return
    }
    if (navRows.some((row) => sameFolder(row.id, pending))) {
      setSelectedId(pending)
      pendingActiveRef.current = null
    }
  }, [activePath, folder, navRows, setSelectedId])

  // 增删改之后要把焦点放回的下一行（等它出现在 DOM 里）
  useEffect(() => {
    const id = focusAfterRender.current
    if (id === null) return
    if (focusTreeRow(treeRef, id)) focusAfterRender.current = null
  })

  // 展开/折叠状态对应行上写 data-tree-expanded，供既有面包屑与测试认
  const confirmDelete = useCallback((): void => {
    if (deleteTarget === null || deleteBusy || folderRef.current === null) return
    const currentFolder = folderRef.current
    const index = navRows.findIndex((row) => row.id === deleteTarget.path)
    const nextId = navRows[index + 1]?.id ?? navRows[index - 1]?.id ?? null
    setDeleteBusy(true)
    deleteEntry(deleteTarget.path)
      .then(() => {
        if (deleteTarget.isDirectory) {
          forgetExpansions(currentFolder, deleteTarget.path)
          listingRef.current.forget(deleteTarget.path)
          setExpandedState(new Set(expandedSet(currentFolder)))
        }
        setDeleteBusy(false)
        setDeleteTarget(null)
        setActionError(null)
        focusAfterRender.current = nextId
        setSelectedId(nextId)
        refreshAllRef.current()
      })
      .catch((cause: unknown) => {
        setDeleteBusy(false)
        setDeleteTarget(null)
        setActionError(`删除失败：${describe(cause)}`)
      })
  }, [deleteBusy, deleteTarget, navRows, setSelectedId])

  const moveEntry = useCallback(
    (source: string, targetPath: string): void => {
      const current = folderRef.current
      if (current === null) return
      setActionError(null)
      renameEntry(source, targetPath)
        .then((result) => {
          const destination = result.path || targetPath
          migrateExpansions(current, source, destination)
          listingRef.current.forget(source)
          setExpandedState(new Set(expandedSet(current)))
          focusAfterRender.current = destination
          setSelectedId(destination)
          refreshAllRef.current()
        })
        .catch((cause: unknown) => setActionError(`移动失败：${describe(cause)}`))
    },
    [setSelectedId],
  )

  const retry = useCallback((): void => {
    if (folder === null) return
    setActionError(null)
    void loadDir(folder, false)
  }, [folder, loadDir])

  const collapseAll = useCallback((): void => {
    const current = folderRef.current
    if (current === null) return
    expandedSet(current).clear()
    setExpandedState(new Set())
    setEditing(null)
    setEditError(null)
  }, [])

  const locateActive = useCallback((): void => {
    const current = folderRef.current
    if (current === null || activePath === undefined) return
    setSelectedId(activePath)
    revealFolderInFileTree(current, activePath, { focus: true })
  }, [activePath, setSelectedId])

  const activeLocatable =
    folder !== null &&
    activePath !== undefined &&
    relativeSegments(folder, activePath) !== null &&
    !hiddenRoots.some((root) => sameFolder(root, activePath) || isWithin(root, activePath))

  // 把正在编辑的行（改名）与新建行插进显示序列，错误行紧跟目标行之后
  const renderNodes = useMemo<RenderNode[]>(() => {
    let nodes: RenderNode[] = baseNodes.map((node) =>
      node.type === 'entry'
        ? { type: 'entry', key: node.key, entry: node.entry, depth: node.depth, expanded: node.expanded }
        : { type: 'hint', key: node.key, depth: node.depth, tone: node.tone, text: node.text, loading: node.loading, folderPath: node.folderPath },
    )
    let targetKey: string | null = null
    if (editing?.mode === 'create') {
      const createNode: RenderNode = {
        type: 'create',
        key: `create:${editing.parentPath}:${editing.kind}`,
        depth: editing.depth,
        kind: editing.kind,
        parentPath: editing.parentPath,
      }
      targetKey = createNode.key
      if (editing.parentPath === folder) {
        nodes = [createNode, ...nodes]
      } else {
        const index = nodes.findIndex((node) => node.type === 'entry' && sameFolder(node.entry.path, editing.parentPath))
        if (index < 0) nodes = [createNode, ...nodes]
        else nodes = [...nodes.slice(0, index + 1), createNode, ...nodes.slice(index + 1)]
      }
    } else if (editing?.mode === 'rename') {
      targetKey = `entry:${editing.path}`
    }
    if (editError !== null && editing !== null && targetKey !== null) {
      const index = nodes.findIndex((node) => node.key === targetKey)
      const target = index >= 0 ? nodes[index] : undefined
      const depth = target?.depth ?? 0
      const errorNode: RenderNode = {
        type: 'hint',
        key: `edit-error:${targetKey}`,
        depth,
        tone: 'danger',
        text: editError,
      }
      if (index >= 0) nodes = [...nodes.slice(0, index + 1), errorNode, ...nodes.slice(index + 1)]
      else nodes = [...nodes, errorNode]
    }
    return nodes
  }, [baseNodes, editError, editing, folder])

  const terminalAvailable = isTerminalAvailable()
  const terminalDisabled = folder === null || !terminalAvailable
  const terminalTitle =
    folder === null
      ? '先打开一个工作台文件夹才能用终端'
      : !terminalAvailable
        ? '终端只在桌面端可用'
        : '在工作台打开终端（Ctrl+`）'

  const emptyVisibleRoot =
    folder !== null &&
    rootState?.listing != null &&
    visibleFileEntries(rootState.listing.entries, hiddenRoots).length === 0

  let body: ReactNode
  if (folder === null) {
    body = (
      <EmptyState
        icon={FolderTree}
        title="还没有工作台"
        hint="打开一个文件夹，它的文件树从这里长出来。"
        action={
          isElectron() ? (
            <Button size="sm" onClick={() => void pickFolderToOpen()}>
              <FolderOpen /> 打开文件夹…
            </Button>
          ) : undefined
        }
      />
    )
  } else if (rootState?.error != null && rootState.listing == null) {
    body = (
      <EmptyState
        icon={FolderTree}
        title="列不出这个文件夹"
        hint={rootState.error}
        action={
          <Button size="sm" onClick={retry}>
            重试
          </Button>
        }
      />
    )
  } else if (rootState?.listing == null) {
    body = showSkeleton ? <SkeletonList rows={6} /> : null
  } else {
    body = (
      <>
        {rootState.error != null && (
          <div className="flex items-center gap-2 px-2 pb-1 text-xs text-danger">
            <span className="min-w-0 flex-1 truncate" title={rootState.error}>
              更新失败：{rootState.error}
            </span>
            <IconButton aria-label="重试刷新文件树" title="重试" onClick={retry}>
              <RefreshCw aria-hidden="true" />
            </IconButton>
          </div>
        )}
        {renderNodes.length === 0 && emptyVisibleRoot ? (
          <EmptyState icon={FolderOpen} title="这个文件夹是空的" hint="把文件放进来，或换一个工作台文件夹。" />
        ) : (
          <div
            ref={treeRef}
            role="tree"
            aria-label="文件树"
            onKeyDown={keyboard.onKeyDown}
            className={stale ? 'opacity-60' : undefined}
            title={stale ? '这是缓存的旧目录，正在更新' : undefined}
          >
            {renderNodes.map((node) => {
              if (node.type === 'hint') {
                if (node.loading === true) return <FileLoadingHint key={node.key} depth={node.depth} />
                return (
                  <TreeHintRow
                    key={node.key}
                    depth={node.depth}
                    tone={node.tone}
                    title={node.tone === 'danger' ? node.text : undefined}
                    action={
                      node.folderPath !== undefined ? (
                        <IconButton
                          aria-label="重试列出这个目录"
                          title="重试"
                          onClick={() => void loadDir(node.folderPath ?? '', false)}
                        >
                          <RefreshCw aria-hidden="true" />
                        </IconButton>
                      ) : undefined
                    }
                  >
                    {node.text}
                  </TreeHintRow>
                )
              }
              if (node.type === 'create') {
                const edit: TreeInlineEdit = {
                  value: editing?.mode === 'create' ? editing.value : '',
                  placeholder: node.kind === 'file' ? '文件名' : '文件夹名',
                  ariaLabel: node.kind === 'file' ? '新建文件名' : '新建文件夹名',
                  onChange: (value) => {
                    setEditing((previous) =>
                      previous?.mode === 'create' && previous.parentPath === node.parentPath ? { ...previous, value } : previous,
                    )
                    setEditError(null)
                  },
                  onCommit: () => void submitEdit(),
                  onCancel: cancelEdit,
                }
                return (
                  <TreeRow
                    key={node.key}
                    rowId={node.key}
                    name=""
                    kind={node.kind === 'folder' ? 'folder' : 'file'}
                    depth={node.depth}
                    tabIndex={-1}
                    editing={edit}
                  />
                )
              }
              const { entry } = node
              const isEditing = editing?.mode === 'rename' && sameFolder(editing.path, entry.path)
              const selected = selectedId !== null && sameFolder(selectedId, entry.path)
              const binary = !entry.is_directory && isBinaryPath(entry.path)
              const checked = resolveFileMove(draggingPath ?? '', entry.path)
              const canDrop = entry.is_directory && draggingPath !== null && checked.ok
              const saveEditing: TreeInlineEdit | null = isEditing
                ? {
                    value: editing?.mode === 'rename' ? editing.value : '',
                    placeholder: entry.name,
                    ariaLabel: `重命名 ${entry.name}`,
                    selectStem: !entry.is_directory,
                    onChange: (value) => {
                      setEditing((previous) =>
                        previous?.mode === 'rename' ? { ...previous, value } : previous,
                      )
                      setEditError(null)
                    },
                    onCommit: () => void submitEdit(),
                    onCancel: cancelEdit,
                  }
                : null
              const row = (
                <TreeRow
                  rowId={entry.path}
                  name={entry.name}
                  kind={entry.is_directory ? 'folder' : 'file'}
                  depth={node.depth}
                  expanded={node.expanded}
                  selected={selected}
                  tabIndex={keyboard.selectedId === entry.path ? 0 : -1}
                  isOpen={!entry.is_directory && openPathSet.has(entry.path.toLowerCase())}
                  isCurrent={!entry.is_directory && activePath !== undefined && sameFolder(activePath, entry.path)}
                  dimmed={binary}
                  dropTarget={canDrop && dropTargetPath === entry.path}
                  dragging={draggingPath === entry.path}
                  editing={saveEditing}
                  data-tree-path={entry.path}
                  onContextMenu={() => setSelectedId(entry.path)}
                  onActivate={() => {
                    setSelectedId(entry.path)
                    if (draggingPath !== null) return
                    toggleNode(entry.path)
                  }}
                  draggable
                  onDragStart={(event) => {
                    event.dataTransfer.setData(FILE_DRAG_TYPE, entry.path)
                    event.dataTransfer.effectAllowed = 'move'
                    setDraggingPath(entry.path)
                    setDropTargetPath(null)
                  }}
                  onDragEnd={() => {
                    setDraggingPath(null)
                    setDropTargetPath(null)
                  }}
                  onDragOver={
                    entry.is_directory
                      ? (event: DragEvent<HTMLDivElement>) => {
                          if (!event.dataTransfer.types.includes(FILE_DRAG_TYPE) || draggingPath === null) return
                          const check = resolveFileMove(draggingPath, entry.path)
                          if (!check.ok) {
                            setDropTargetPath((held) => (held === entry.path ? null : held))
                            return
                          }
                          event.preventDefault()
                          event.stopPropagation()
                          event.dataTransfer.dropEffect = 'move'
                          setDropTargetPath(entry.path)
                        }
                      : undefined
                  }
                  onDragLeave={
                    entry.is_directory
                      ? (event: DragEvent<HTMLDivElement>) => {
                          const next = event.relatedTarget
                          if (next instanceof Node && event.currentTarget.contains(next)) return
                          setDropTargetPath((held) => (held === entry.path ? null : held))
                        }
                      : undefined
                  }
                  onDrop={
                    entry.is_directory
                      ? (event: DragEvent<HTMLDivElement>) => {
                          if (!event.dataTransfer.types.includes(FILE_DRAG_TYPE)) return
                          event.preventDefault()
                          event.stopPropagation()
                          const source = draggingPath ?? event.dataTransfer.getData(FILE_DRAG_TYPE)
                          setDropTargetPath(null)
                          setDraggingPath(null)
                          if (source === '') return
                          const check = resolveFileMove(source, entry.path)
                          if (check.ok) moveEntry(source, check.targetPath)
                        }
                      : undefined
                  }
                />
              )
              return (
                <ContextMenu
                  key={node.key}
                  onOpenChange={(open) => {
                    if (open) return
                    const returnTo = entry.path
                    requestAnimationFrame(() => {
                      if (document.querySelector('[data-slot="dialog-content"]') !== null) return
                      const activeElement = document.activeElement
                      if (activeElement instanceof HTMLInputElement || activeElement instanceof HTMLTextAreaElement) return
                      focusTreeRow(treeRef, returnTo)
                    })
                  }}
                >
                  <ContextMenuTrigger render={row} />
                  <ContextMenuContent className="w-48">
                    <ContextMenuItem onClick={() => beginCreate('file', entry.is_directory ? entry.path : parentDir(entry.path))}>
                      <FilePlus aria-hidden="true" /> 新建文件
                    </ContextMenuItem>
                    <ContextMenuItem onClick={() => beginCreate('folder', entry.is_directory ? entry.path : parentDir(entry.path))}>
                      <FolderPlus aria-hidden="true" /> 新建文件夹
                    </ContextMenuItem>
                    <ContextMenuSeparator />
                    <ContextMenuItem onClick={() => beginRename(entry.path)}>
                      <Pencil aria-hidden="true" /> 重命名
                      <ContextMenuShortcut>F2</ContextMenuShortcut>
                    </ContextMenuItem>
                    <ContextMenuItem className="text-danger" onClick={() => requestDelete(entry.path)}>
                      <Trash2 aria-hidden="true" /> 删除
                      <ContextMenuShortcut>Delete</ContextMenuShortcut>
                    </ContextMenuItem>
                    <ContextMenuSeparator />
                    <ContextMenuItem onClick={() => copyText(entry.path)}>
                      <Copy aria-hidden="true" /> 复制路径
                    </ContextMenuItem>
                    <ContextMenuItem onClick={() => copyText(relativeDisplayPath(folder, entry.path))}>
                      <Copy aria-hidden="true" /> 复制相对路径
                    </ContextMenuItem>
                    {canOpenWithSystem() && (
                      <ContextMenuItem onClick={() => openWithSystem(entry.path)}>
                        <ExternalLink aria-hidden="true" /> 用系统程序打开
                      </ContextMenuItem>
                    )}
                  </ContextMenuContent>
                </ContextMenu>
              )
            })}
          </div>
        )}
      </>
    )
  }

  let deleteCopy: DeleteConfirmCopy | null = null
  if (deleteTarget !== null) deleteCopy = fileDeleteCopy(deleteTarget.name, deleteTarget.isDirectory)

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-section="file-tree">
      <div className="flex h-7 shrink-0 items-center gap-1 px-2">
        <span className="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground">文件</span>
        <IconButton
          aria-label="新建文件"
          title={folder === null ? '先打开一个工作台文件夹' : '新建文件'}
          disabled={folder === null}
          onClick={() => beginCreate('file')}
        >
          <FilePlus aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="新建文件夹"
          title={folder === null ? '先打开一个工作台文件夹' : '新建文件夹'}
          disabled={folder === null}
          onClick={() => beginCreate('folder')}
        >
          <FolderPlus aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="刷新"
          title={folder === null ? '先打开一个工作台文件夹' : '刷新文件树（外部改动靠刷新发现）'}
          disabled={folder === null}
          onClick={refreshAll}
        >
          <RefreshCw aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="全部折叠"
          title={folder === null ? '先打开一个工作台文件夹' : '全部折叠'}
          disabled={folder === null}
          onClick={collapseAll}
        >
          <ChevronsUp aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="终端"
          title={terminalTitle}
          disabled={terminalDisabled}
          onClick={() => {
            void openTerminalTab()
              .then(() => setTerminalError(null))
              .catch((cause: unknown) => setTerminalError(describe(cause)))
          }}
        >
          <SquareTerminal aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="定位到当前文件"
          title={activeLocatable ? '定位到当前文件' : '当前没有在树里的打开文件'}
          disabled={!activeLocatable}
          onClick={locateActive}
        >
          <LocateFixed aria-hidden="true" />
        </IconButton>
      </div>
      {openError !== null && <p className="px-2 pb-1 text-xs text-danger">{openError}</p>}
      {terminalError !== null && <p className="px-2 pb-1 text-xs text-danger">{terminalError}</p>}
      {actionError !== null && <p className="px-2 pb-1 text-xs text-danger">{actionError}</p>}
      {notice !== null && (
        <p className="px-2 pb-1 text-xs text-muted-foreground">二进制文件，暂不支持预览：{notice}</p>
      )}
      {rootState !== undefined && stale && (
        <p className="px-2 pb-1 text-xs text-muted-foreground">这是缓存的旧目录，正在更新</p>
      )}
      {/* 树自己的滚动容器：滚动位置按文件夹记着，切走再回来还在 */}
      <div
        ref={scrollRef}
        className="min-h-0 flex-1 overflow-y-auto"
        onScroll={(event) => {
          const current = folderRef.current
          if (current !== null) scrollByFolder.set(current, event.currentTarget.scrollTop)
        }}
      >
        {body}
      </div>
      {deleteTarget !== null && deleteCopy !== null && (
        <DeleteConfirmDialog
          copy={deleteCopy}
          busy={deleteBusy}
          finalFocus={() => findRowElement(treeRef.current, deleteTarget.path)}
          onConfirm={confirmDelete}
          onCancel={() => setDeleteTarget(null)}
        />
      )}
    </div>
  )
}