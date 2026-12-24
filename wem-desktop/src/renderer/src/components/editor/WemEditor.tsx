/**
 * WemEditor — 文档编辑器
 *
 * 打开一篇文档拿到整棵块树和一个版本号。每一次改动先改本地的树，界面立刻是改完的样子；
 * 再按顺序发给后端，每一步带上前一步交回的版本号。后端只做校验和落盘，不替用户改数据，
 * 所以本地的树就是落盘的树，不等回包再整篇重拉。
 *
 * 别处改了这篇文档时后端会通知。收到通知先重新打开一遍：版本号和自己手里的一样，
 * 是自己刚才那次改动传回来的，什么都不做；不一样、并且本地没有没发出去的改动，
 * 才换成后端的那一版。只认自己这个工作空间、这篇文档的通知。
 *
 * 打开的是不在知识库里的单文件（给了 filePath）时走另一套落盘：没有块级接口，每一步都是把当前整棵树
 * 存回原文件（documents.save_file）；标题在树根上，跟着整棵树一起存。图片不能插（资源只存得进知识库
 * 里的文档包）；大纲照常，搜索用不了。
 */
// 块编辑器的样式必须随组件进来（否则整篇文档渲染成无样式的裸 HTML）
import './editor.css'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { DocTreeView } from '@/api/generated/DocTreeView'
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import type { BlockType } from '@/types/blockType'
import type { BlockAction as BlockLayerAction } from '@/components/block/BlockActionLayer'
import * as api from '@/api/knowledge'
import { putAsset } from '@/api/assets'
import { wsClient } from '@/api/wsClient'
import { BlockTreeRenderer } from './BlockTreeRenderer'
import { findBlockById, flattenTree, insertAfter, parentOf } from './core/BlockOperations'
import {
  executeAddBlockAfter,
  executeConvertBlock,
  executeDelete,
  executeDeleteListItem,
  executeDeleteRange,
  executeDuplicate,
  executeExitCodeBlock,
  executeExitList,
  executeFocusNext,
  executeFocusPrevious,
  executeIndentListItem,
  executeMerge,
  executeMergeNext,
  executeMove,
  executeMoveVertical,
  executeOutdentListItem,
  executeSplit,
  executeToggleListType,
  executeUpdateBlock,
  runEditorCommand,
} from './core/Commands'
import type { CommandContext } from './core/Commands'
import { executeSmartPaste } from './core/smartPaste'
import { headingLevel, makeNode } from './core/node'
import { planReplay } from './core/replay'
import { reconcileTrees } from './core/reconcile'
import { clearTarget, useEditorSession } from './core/session'
import type { BlockAction } from './core/actions'
import type { EditorSelection } from './core/EditorSelection'
import { getSelectedBlockIdsSet } from './core/EditorSelection'
import { useSelectionManager } from './hooks/useSelectionManager'
import { useBlockDrag } from './hooks/useBlockDrag'

import { SlashMenuProvider, type SlashMenuItem } from './contexts/SlashMenuContext'
import { SlashCommandMenu } from './popups/SlashCommandMenu'
import { InlineToolbar } from './popups/InlineToolbar'
import { MathEditPopup } from './popups/MathEditPopup'
import { HeadingNumberingProvider, computeHeadingNumbers } from './contexts/HeadingNumbering'
import { UndoStack } from './core/undo/UndoStack'
import { findEditable, focusBlock, getCursorPosition, syncBlockContent } from './core/SelectionManager'
import { useContentSave } from './hooks/useContentSave'
import { flushBeforeLeave } from './core/pendingSaves'
import { slashCommandContent } from './core/slashCommand'
import { resetHeavyBlocks } from './core/heavy'
import { isComposing, resetComposition } from './core/composition'
import {
  canAdoptRemote,
  createSyncScheduler,
  runRemoteSync,
  type SyncOutcome,
  type SyncScheduler,
} from './core/notifySync'
import { useImageHandlers } from './hooks/useImageHandlers'
import { useUndoRedo } from './hooks/useUndoRedo'
import { useSettingsStore } from '@/stores/settingsStore'
import { INLINE_FORMATS, applyInlineFormat, canFormatBlock } from './core/inlineFormat'

// 两次「别处改了」的同步开始之间至少隔这么久：一次存盘连着来几条通知，各走一遍打开整篇太贵；
// 一收到就跑（不设尾防抖），这 50 ms 只用来把同一批通知合进来，写方一直不停手也饿不住
const MIN_SYNC_GAP_MS = 50

/**
 * 同步失败后的重试退避：2 秒起，每次翻倍，封顶 30 秒。
 * 从 2 秒起：网络抖一下或正在重连时别立刻再撞一次；翻倍封顶：持续失败时最低 30 秒才问一次，
 * 不会狂打 daemon，恢复后最坏 30 秒也能追上。
 */
const SYNC_RETRY_FIRST_MS = 2_000
const SYNC_RETRY_MAX_MS = 30_000

// ─── Props ──────────────────────────────────────────────────────

export type WemEditorProps = {
  /**
   * 这个编辑器所在的标签是不是当前活动的。只让活动的那一篇把树写进 session：
   * 非活动标签仍挂载着，都写的话大纲面板会显示另一篇文档。
   */
  active?: boolean
  readonly?: boolean
  placeholder?: string
} & (
  /** 知识库里的文档：句柄和文档 id */
  | { workspace: string; documentId: string; filePath?: undefined }
  /** 不在知识库里的单文件：磁盘上的路径。文档 id 要打开之后从文件里读到 */
  | { filePath: string; workspace?: undefined; documentId?: undefined }
)

// ─── Main Component ─────────────────────────────────────────────

export function WemEditor(props: WemEditorProps) {
  const { active = true, readonly = false, placeholder = '输入内容，或输入 / 插入块…' } = props
  const isFile = props.filePath !== undefined
  const filePath = props.filePath ?? ''
  // 知识库里的文档：标签给的句柄和文档 id。单文件没有句柄、打开之前也没有文档 id：
  // 块级接口只在知识库里的文档上用（单文件每一步都是整棵存回文件，见 commit），这里空着不碍事
  const workspace = props.workspace ?? ''
  const documentId = props.documentId ?? ''
  const [tree, setTreeState] = useState<BlockNodeView[]>([])
  // 结构（块的类型、层级、容器）改一次的计数：标题编号只跟结构走，打字只改正文，不该每键重算
  const [structureTick, setStructureTick] = useState(0)
  const [title, setTitle] = useState('')
  // 标题的草稿。编辑器报上来的标题变了，草稿跟着换；没存上的时候也退回它
  const [titleDraft, setTitleDraft] = useState('')
  const [titleDraftSource, setTitleDraftSource] = useState('')
  if (titleDraftSource !== title) {
    setTitleDraftSource(title)
    setTitleDraft(title)
  }
  const [loaded, setLoaded] = useState(false)
  const [gone, setGone] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const [collapsedIds, setCollapsedIds] = useState<Set<string>>(new Set())
  const [selectedBlockIds, setSelectedBlockIds] = useState<Set<string>>(new Set())
  // 标题编号是编辑器自己的设置，直接从设置店读，不经标签页转手
  const headingNumbering = useSettingsStore((state) => state.settings.editor.headingNumbering)

  const rootRef = useRef<HTMLDivElement>(null)
  // treeRef.current 是单一的真相：命令读它、改它，React 的 state 只是它的影子
  const treeRef = useRef<BlockNodeView[]>([])
  const undoStackRef = useRef(new UndoStack())
  // 打开的那一版文档的根（id、类型、属性）：单文件存回时树根原样带上，文档 id 也在它上面
  const docRootRef = useRef<{ id: string; type: string; props: Record<string, unknown> } | null>(null)
  // 单文件存回时树根上的标题：改标题先记在这里，随整棵树一起写进去
  const titleForSaveRef = useRef('')
  /** 当前编辑的是哪一篇：知识库里的文档用标签给的 id，单文件用打开时读到的文档 id */
  const ownDocId = useCallback(
    (): string => (isFile ? (docRootRef.current?.id ?? '') : documentId),
    [isFile, documentId],
  )

  // 落盘的状态。版本号是后端交回的、这一版正文的哈希
  const versionRef = useRef<string | null>(null)
  const chainRef = useRef<Promise<void>>(Promise.resolve())
  const unsentRef = useRef(0)
  const needsSyncRef = useRef(false)
  const syncFailureNoticeRef = useRef<string | null>(null)
  // 提交队列每空一次记一下。要同步的话由下面「同步」那一段响应
  const [idleTick, setIdleTick] = useState(0)

  // ─── 树 ──────────────────────────────────────────────────────

  /** 换树。打字（contentOnly）不动结构，不打 structureTick；其余每一处换树都当结构可能变了 */
  const applyTree = useCallback((next: BlockNodeView[], contentOnly = false) => {
    treeRef.current = next
    setTreeState(next)
    if (!contentOnly) setStructureTick((tick) => tick + 1)
  }, [])

  /** 同步更新，命令靠它让 DOM 立刻跟上，下一步按键读到的才是新结构。 */
  const setTreeSync = useCallback((updater: (prev: BlockNodeView[]) => BlockNodeView[]) => {
    const next = updater(treeRef.current)
    treeRef.current = next
    flushSync(() => {
      setTreeState(next)
      setStructureTick((tick) => tick + 1)
    })
  }, [])

  const headingNumberMap = useMemo(() => {
    if (!headingNumbering) return null
    // 读的是 treeRef 里当下那棵树：structureTick 变了才重算，打字那几帧不碰它
    return computeHeadingNumbers(treeRef.current)
    // structureTick 不进闭包体，它就是这个 memo 的失效信号（打字改正文不涨它）
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [headingNumbering, structureTick, treeRef])


  // ─── 失败 ────────────────────────────────────────────────────

  const reportFailure = useCallback((label: string, error: unknown) => {
    if (api.isStale(error)) {
      // 文档在别处被改过，这一步没存上。等本地发完，换成后端的那一版
      needsSyncRef.current = true
      setNotice('这篇文档在别处被改过，你刚才那一步没有保存，这里会换成最新的一版。')
      return
    }
    if (isFile && api.isNotFound(error)) {
      // 文件不在了（被删、被移走）：这一篇没法再存
      setGone(true)
      return
    }
    console.error(`[editor] ${label} 没有保存成功`, error)
    setNotice(`有一步没有保存成功（${label}）。检查连接之后重新打开这篇文档。`)
  }, [isFile])

  // ─── 提交 ────────────────────────────────────────────────────

  /** 单文件整棵树（根上的 id、类型、标题、属性都在）：documents.save_file 要的就是它 */
  const buildFileTree = useCallback((): DocTreeView => {
    const root = docRootRef.current
    return {
      id: root?.id ?? '',
      type: root?.type ?? 'doc',
      title: titleForSaveRef.current,
      props: root?.props ?? {},
      children: treeRef.current,
    }
  }, [])

  /** 这一步怎么落盘：单文件没有块级接口，每一步都把整棵树存回文件（树按发送那一刻取）；知识库文档走调用点给的块级接口 */
  const persistStep = useCallback(
    (knowledge: (version: string) => Promise<DocumentSnapshot>) =>
      isFile
        ? (version: string) => api.saveDocumentFile(filePath, buildFileTree(), version)
        : knowledge,
    [isFile, filePath, buildFileTree],
  )

  /**
   * 把一步落盘排进队列。按调用的先后顺序执行，每一步带上前一步交回的版本号。
   * 交回这一步做完之后的文档；失败时拒绝，同时已经报过错。版本号还没拿到（未打开完/已关闭）就不发。
   */
  const commit = useCallback(
    (label: string, persist: (version: string) => Promise<DocumentSnapshot>) => {
      unsentRef.current += 1
      const attempt = async (): Promise<DocumentSnapshot | null> => {
        try {
          const version = versionRef.current
          // 协议要必填版本号：还没打开完或已关闭时没东西可发，跳过
          if (version === null) return null
          const snapshot = await persist(version)
          versionRef.current = snapshot.version
          return snapshot
        } finally {
          unsentRef.current -= 1
          if (unsentRef.current === 0) setIdleTick((tick) => tick + 1)
        }
      }
      // 前一步成败都接着做这一步，队列不能被一步失败带断
      const turn = chainRef.current.then(attempt, attempt)
      chainRef.current = turn.then(
        () => undefined,
        () => undefined,
      )
      turn.catch((error) => reportFailure(label, error))
      return turn
    },
    [reportFailure],
  )

  /**
   * 改标题。标题算进版本号（规范形式连标题一起哈希），所以它必须和正文走同一条队列、
   * 带同一个版本号：交回的新版本号进 versionRef，紧接着的正文保存才不会拿着改标题之前的
   * 版本被拒。单独发一次改名、把交回的版本号丢掉，下一篇正文就必然被判成「别处改过」。
   */
  const commitTitle = useCallback(() => {
    const next = titleDraft.trim()
    // 空的标题和没改的标题都不发
    if (!next || next === title) {
      setTitleDraft(title)
      return
    }
    // 单文件的标题在树根上：先记进要存的树，随整棵树写进去（知识库里的文档走改名接口）
    if (isFile) titleForSaveRef.current = next
    commit('rename', persistStep((version) => api.renameDocument(workspace, documentId, next, version)))
      .then((snapshot) => {
        if (snapshot === null) return
        setTitle(snapshot.document.title)
        titleForSaveRef.current = snapshot.document.title
      })
      // 没存上：commit 已经报过错（别处改过时随后会换成最新的一版，标题跟着过来）
      .catch(() => {
        setTitleDraft(title)
        if (isFile) titleForSaveRef.current = title
      })
  }, [isFile, titleDraft, title, persistStep, commit, workspace, documentId])

  // ─── 正文输入 ────────────────────────────────────────────────

  // 打字只改正文：结构计数不动（标题编号不用重算，见 structureTick）
  const applyContentTree = useCallback((next: BlockNodeView[]) => applyTree(next, true), [applyTree])

  const {
    handleContentChange,
    cancelPendingSave,
    takePending,
    pendingBlockIds,
    pendingCount,
    flushAllPendingSaves,
  } = useContentSave({
    treeRef,
    undoStackRef,
    setTreeState: applyContentTree,
    save: (blockId, content) => {
      void commit(
        `content:${blockId}`,
        persistStep((version) => api.updateBlock(workspace, documentId, blockId, { content }, version)),
      )
    },
  })

  // ─── 从后端拿一版 ────────────────────────────────────────────

  /** 换成后端的这一版。光标原来在编辑器里的话，换完还停在那个块上。 */
  const adopt = useCallback(
    (snapshot: DocumentSnapshot) => {
      const inside = rootRef.current?.contains(document.activeElement)
      const cursor = inside ? getCursorPosition() : null
      const before = treeRef.current
      versionRef.current = snapshot.version
      docRootRef.current = {
        id: snapshot.document.id,
        type: snapshot.document.type,
        props: snapshot.document.props,
      }
      titleForSaveRef.current = snapshot.document.title
      setTitle(snapshot.document.title)
      // 后端给的是整棵新树：按 id 和值对一遍，没变的块沿用旧对象，React 只重画变了的那几块
      const next = reconcileTrees(before, snapshot.document.children)
      applyTree(next)
      syncChangedText(before, next)
      // 手里这棵树换成别处那一版了：本地撤销栈里的快照是上一版树的，按它回退对不上
      undoStackRef.current.clear()
      if (cursor) requestAnimationFrame(() => focusBlock(cursor.blockId, cursor.offset))
    },
    [applyTree],
  )

  const showSyncFailure = useCallback((message: string) => {
    syncFailureNoticeRef.current = message
    setNotice(message)
  }, [])

  /** 同步成功后只撤掉自己那条失败提示，页面上别的提示不碰 */
  const clearSyncFailureNotice = useCallback(() => {
    const message = syncFailureNoticeRef.current
    if (message === null) return
    syncFailureNoticeRef.current = null
    setNotice((current) => (current === message ? null : current))
  }, [])

  const isClean = useCallback(
    () =>
      canAdoptRemote({
        unsent: unsentRef.current,
        pendingSaves: pendingCount(),
        composing: isComposing(),
        titleDraft,
        title,
      }),
    [pendingCount, titleDraft, title],
  )

  /**
   * 重新打开这篇文档。和自己手里的一版一样就不换。
   * 还没打开过的文档没什么可同步的，打开的那一次拿到的就是最新的。
   */
  const syncFromServer = useCallback(
    (): Promise<SyncOutcome> =>
      runRemoteSync({
        isClean,
        version: () => versionRef.current,
        open: () => (isFile ? api.openDocumentFile(filePath) : api.openDocument(workspace, documentId)),
        isNotFound: api.isNotFound,
        adopt,
        setNeedsSync: (on) => {
          needsSyncRef.current = on
        },
        onFailure: showSyncFailure,
        onRecovered: clearSyncFailureNotice,
        onGone: () => setGone(true),
      }),
    [isClean, isFile, filePath, workspace, documentId, adopt, showSyncFailure, clearSyncFailureNotice],
  )

  const syncFromServerRef = useRef(syncFromServer)
  syncFromServerRef.current = syncFromServer
  const syncSchedulerRef = useRef<SyncScheduler | null>(null)

  useEffect(() => {
    const scheduler = createSyncScheduler({
      gapMs: MIN_SYNC_GAP_MS,
      retryBackoff: { firstMs: SYNC_RETRY_FIRST_MS, maxMs: SYNC_RETRY_MAX_MS },
      run: () => syncFromServerRef.current(),
    })
    syncSchedulerRef.current = scheduler
    return () => {
      scheduler.dispose()
      syncSchedulerRef.current = null
      // 模块级状态只属于这一篇编辑器：重块挂载史、实测高度与 IME 组合态，卸载时一起清
      resetHeavyBlocks()
      resetComposition()
    }
  }, [])

  // 本地都发完了才去同步，不然会把还没发出去的改动冲掉
  useEffect(() => {
    if (needsSyncRef.current) syncSchedulerRef.current?.wake()
  }, [idleTick, syncFromServer])

  // ─── 打开文档 ────────────────────────────────────────────────

  useEffect(() => {
    let cancelled = false
    setLoaded(false)
    setGone(false)
    setNotice(null)
    syncFailureNoticeRef.current = null
    setCollapsedIds(new Set())
    undoStackRef.current.clear()
    versionRef.current = null
    needsSyncRef.current = false
    docRootRef.current = null

    wsClient
      .connect()
      .then(async () => {
        const snapshot = isFile ? await api.openDocumentFile(filePath) : await api.openDocument(workspace, documentId)
        if (!cancelled) {
          adopt(snapshot)
          setLoaded(true)
        }
      })
      .catch((error) => {
        if (cancelled) return
        if (api.isNotFound(error)) {
          setGone(true)
          setLoaded(true)
        } else {
          console.error('[editor] 打开文档失败', error)
        }
      })

    return () => {
      cancelled = true
      // 换文档之前，把还没发出去的正文排进同一条队列（单文件的树在离开这一刻冻住）
      flushBeforeLeave(
        { isFile, pendingBlockIds, takePending, buildFileTree },
        {
          commitFile: (label, tree) => {
            void commit(label, (version) => api.saveDocumentFile(filePath, tree, version)).catch(() => {})
          },
          commitContent: (blockId, content) => {
            void commit(`content:${blockId}`, (version) =>
              api.updateBlock(workspace, documentId, blockId, { content }, version),
            ).catch(() => {})
          },
        },
      )
    }
  }, [isFile, filePath, workspace, documentId, adopt, pendingBlockIds, takePending, commit, buildFileTree])

  // ─── 别处的改动 ──────────────────────────────────────────────

  useEffect(() => {
    // 单文件不在索引里，daemon 不会为它发广播；别处的改动到存的时候版本对不上才知道
    if (isFile) return
    // 别的工作空间、别的文档的通知不是这篇的
    const ours = (params: unknown) =>
      api.isDocumentEvent(params) && params.workspace === workspace && params.doc_id === documentId
    const offs = [
      wsClient.onNotification(api.DOCUMENT_CHANGED, (params) => {
        if (ours(params)) syncSchedulerRef.current?.notify()
      }),
      wsClient.onNotification(api.DOCUMENT_DELETED, (params) => {
        if (ours(params)) setGone(true)
      }),
    ]
    return () => {
      offs.forEach((off) => off())
    }
  }, [isFile, workspace, documentId])

  // ─── 给面板看的状态 ──────────────────────────────────────────

  useEffect(() => {
    if (!active) return
    useEditorSession.setState({
      workspace: isFile ? null : workspace,
      docId: ownDocId(),
      filePath: isFile ? filePath : null,
      title,
      tree,
    })
  }, [active, isFile, filePath, workspace, ownDocId, title, tree])

  useEffect(() => () => {
    // 只清自己那一篇：关掉一个非活动的文档标签，不能把活动文档的 session 抹掉
    if (useEditorSession.getState().docId !== ownDocId()) return
    useEditorSession.setState({ workspace: null, docId: null, filePath: null, title: '', tree: [], focusBlockId: null })
  }, [ownDocId, isFile, filePath])

  // 面板要求停到某个块上：文档打开之后滚过去、聚焦。
  // 目标在会话里是随时可来的（打开另一篇、或者就在这一篇里点大纲/搜索结果），得订阅着它
  const target = useEditorSession((state) => state.target)
  useEffect(() => {
    if (!loaded || target === null) return
    if (!target || target.workspace !== (isFile ? null : workspace) || target.docId !== ownDocId()) return
    clearTarget()
    if (!target.blockId) return
    requestAnimationFrame(() => {
      document
        .querySelector(`[data-block-id="${target.blockId}"]`)
        ?.scrollIntoView({ block: 'center' })
      focusBlock(target.blockId!, 0)
    })
  }, [target, isFile, workspace, ownDocId, loaded])

  // ─── 跨块选区 ────────────────────────────────────────────────

  const crossBlockSelectionRef = useRef(false)
  const selectionRef = useRef<EditorSelection | null>(null)
  /** 块级选中的顶层块下标范围（Esc 建出来的那套） */
  const blockRangeRef = useRef<{ anchor: number; extent: number } | null>(null)
  const clearSelectionRef = useRef<() => void>(() => {})

  const handleSelectionChange = useCallback((newSelection: EditorSelection | null) => {
    crossBlockSelectionRef.current = newSelection !== null
    selectionRef.current = newSelection
    if (newSelection) blockRangeRef.current = null
    const ids = getSelectedBlockIdsSet(treeRef.current, newSelection)
    setSelectedBlockIds(ids)
    useEditorSession.setState({ focusBlockId: ids.values().next().value ?? null })

    window.dispatchEvent(
      new CustomEvent('wem:block-selection', {
        detail: { blocks: Array.from(ids, (id) => ({ id })) },
      }),
    )
  }, [])

  const { selectionHandlers, clearSelection } = useSelectionManager({
    onSelectionChange: handleSelectionChange,
  })
  clearSelectionRef.current = clearSelection

  // ─── 块级选中（Esc 建出来的那套，单位是顶层块） ──────────────

  const applyBlockRange = useCallback((anchor: number, extent: number) => {
    const root = treeRef.current
    const from = Math.max(0, Math.min(anchor, extent))
    const to = Math.min(root.length - 1, Math.max(anchor, extent))
    if (to < from) return
    blockRangeRef.current = { anchor: from, extent: to }
    setSelectedBlockIds(new Set(root.slice(from, to + 1).map((block) => block.id)))
  }, [])

  const clearBlockSelection = useCallback(() => {
    if (!blockRangeRef.current) return
    blockRangeRef.current = null
    setSelectedBlockIds(new Set())
  }, [])

  const handleEditorFocusIn = useCallback((e: React.FocusEvent<HTMLDivElement>) => {
    const blockEl = (e.target as HTMLElement).closest('[data-block-id]')
    const blockId = blockEl?.getAttribute('data-block-id')
    if (!blockId) return
    useEditorSession.setState({ focusBlockId: blockId })
    window.dispatchEvent(new CustomEvent('wem:block-selection', { detail: { blocks: [{ id: blockId }] } }))
  }, [])

  // ─── 命令 ────────────────────────────────────────────────────

  const flushPendingSave = useCallback(
    (blockId: string) => {
      const content = takePending(blockId)
      if (content === null) return
      void commit(
        `content:${blockId}`,
        persistStep((version) => api.updateBlock(workspace, documentId, blockId, { content }, version)),
      )
    },
    [takePending, commit, persistStep, workspace, documentId],
  )

  const ctx = useMemo<CommandContext>(
    () => ({
      workspace,
      documentId,
      getTree: () => treeRef.current,
      setTreeSync,
      cancelPendingSave,
      takePendingSave: takePending,
      flushPendingSave,
      commit: (label, send) => commit(label, persistStep(send)),
      focus: (blockId, offset, options) => {
        if (options?.soon) requestAnimationFrame(() => focusBlock(blockId, offset))
        else focusBlock(blockId, offset)
      },
    }),
    [workspace, documentId, setTreeSync, cancelPendingSave, takePending, flushPendingSave, commit, persistStep],
  )

  /** 跑一个命令。树变了就记一条撤销：树的操作都是不可变的，原来的数组就是改之前的快照。 */
  const runCommand = useCallback(
    (command: (context: CommandContext) => void) => {
      runEditorCommand(
        ctx,
        {
          getTree: () => treeRef.current,
          getCursor: getCursorPosition,
          flushPendingSaves: flushAllPendingSaves,
          undoStack: undoStackRef.current,
        },
        command,
      )
    },
    [ctx, flushAllPendingSaves],
  )

  /** 给一个已有的图片块换图：先把文件存进包里，再改它指向的资源。 */
  const replaceImage = useCallback(
    async (blockId: string, file: File) => {
      if (isFile) {
        setNotice('单文件文档不支持换图。')
        return
      }
      let assetId = ''
      await commit(`asset:${file.name}`, async (version) => {
        const stored = await putAsset(workspace, documentId, file, version)
        assetId = stored.assetId
        return stored.snapshot
      })
      runCommand((context) => executeUpdateBlock(context, { blockId, ref: assetId }))
    },
    [isFile, commit, workspace, documentId, runCommand],
  )

  // 拖拽的回调要先拿到一个稳定的引用，再转给最新的 handleAction
  const handleActionRef = useRef<(action: BlockAction) => void>(() => {})
  const handleDragAction = useCallback((action: BlockAction) => {
    handleActionRef.current(action)
  }, [])

  const { dragState, dragHandlers } = useBlockDrag({
    getTree: () => treeRef.current,
    onAction: handleDragAction,
  })

  const handleAction = useCallback(
    (action: BlockAction) => {
      if (selectionRef.current) clearSelectionRef.current()
      clearBlockSelection()
      switch (action.type) {
        case 'split':
          runCommand((context) => executeSplit(context))
          break
        case 'delete': {
          const { blockId } = action
          runCommand((context) => executeDelete(context, blockId))
          break
        }
        case 'merge-with-previous': {
          const { blockId } = action
          runCommand((context) => executeMerge(context, blockId))
          break
        }
        case 'merge-with-next': {
          const { blockId } = action
          runCommand((context) => executeMergeNext(context, blockId))
          break
        }
        case 'convert-block': {
          const { blockId, content, blockType, props } = action
          runCommand((context) => executeConvertBlock(context, { blockId, content, blockType, props }))
          break
        }
        case 'update-block': {
          const { blockId, content, ref, props, removeProps } = action
          runCommand((context) => executeUpdateBlock(context, { blockId, content, ref, props, removeProps }))
          break
        }
        case 'delete-range': {
          const { blockIds } = action
          if (blockIds.length > 0) runCommand((context) => executeDeleteRange(context, blockIds))
          break
        }
        case 'move-block': {
          const { blockId, target } = action
          runCommand((context) => {
            // 放不下（装不进那一层、列表项拖出列表、放进自己的子树）：树不动，告诉一声
            if (!executeMove(context, { blockId, target })) setNotice('这里放不下这一块。')
          })
          break
        }
        case 'toggle-list-type': {
          const { blockId } = action
          runCommand((context) => executeToggleListType(context, blockId))
          break
        }
        case 'indent-list-item': {
          const { blockIds } = action
          runCommand((context) => executeIndentListItem(context, blockIds))
          break
        }
        case 'outdent-list-item': {
          const { blockIds } = action
          runCommand((context) => executeOutdentListItem(context, blockIds))
          break
        }
        case 'move-block-vertical': {
          const { blockId, direction } = action
          runCommand((context) => executeMoveVertical(context, blockId, direction))
          break
        }
        case 'exit-list': {
          const { blockId } = action
          runCommand((context) => executeExitList(context, blockId))
          break
        }
        case 'delete-list-item': {
          const { blockId, direction } = action
          runCommand((context) => executeDeleteListItem(context, blockId, direction))
          break
        }
        case 'exit-code-block': {
          const { blockId, content } = action
          runCommand((context) => executeExitCodeBlock(context, blockId, content))
          break
        }
        case 'add-block-after': {
          const { blockId } = action
          runCommand((context) => executeAddBlockAfter(context, blockId))
          break
        }
        case 'smart-paste': {
          const { blockId, blocks } = action
          runCommand((context) => executeSmartPaste(context, { blockId, blocks }))
          break
        }
        case 'set-image': {
          const { blockId, file } = action
          // 存不进去时 commit 已经报过错
          replaceImage(blockId, file).catch(() => {})
          break
        }
        // 只是移动光标，不动树，不进撤销
        case 'focus-previous':
          executeFocusPrevious(ctx, action.blockId)
          break
        case 'focus-next':
          executeFocusNext(ctx, action.blockId)
          break
      }
    },
    [runCommand, ctx, replaceImage, clearBlockSelection],
  )

  useEffect(() => {
    handleActionRef.current = handleAction
  })

  // ─── 撤销和重做 ──────────────────────────────────────────────

  /** 把树换成目标的样子，再让后端照着追上。 */
  const restoreTree = useCallback(
    (target: BlockNodeView[]) => {
      const before = treeRef.current
      const plan = planReplay(before, target)
      if (!plan) {
        setNotice('这一步没法回退：要回到的位置已经不成立。')
        return
      }
      treeRef.current = target
      flushSync(() => {
        setTreeState(target)
        setStructureTick((tick) => tick + 1)
      })
      syncChangedText(before, target)
      for (const step of plan) {
        if (step.kind === 'delete') {
          void commit(
            `delete:${step.blockId}`,
            persistStep((version) => api.deleteBlock(workspace, documentId, step.blockId, version)),
          )
        } else if (step.kind === 'update') {
          void commit(
            `update:${step.blockId}`,
            persistStep((version) => api.updateBlock(workspace, documentId, step.blockId, step.change, version)),
          )
        } else if (step.kind === 'insert') {
          void commit(
            `insert:${step.block.id}`,
            persistStep((version) => api.insertBlock(workspace, documentId, step.at, step.block, version)),
          )
        } else {
          void commit(
            `move:${step.blockId}`,
            persistStep((version) => api.moveBlock(workspace, documentId, step.blockId, step.to, version)),
          )
        }
      }
    },
    [commit, persistStep, workspace, documentId],
  )

  const { handleUndo, handleRedo } = useUndoRedo({
    undoStackRef,
    getTree: () => treeRef.current,
    setTreeSync,
    cancelPendingSave,
    flushPendingSaves: flushAllPendingSaves,
    saveContent: (blockId, content) => {
      void commit(
        `content:${blockId}`,
        persistStep((version) => api.updateBlock(workspace, documentId, blockId, { content }, version)),
      )
    },
    restoreTree,
  })

  // ─── 图片 ────────────────────────────────────────────────────

  const insertImage = useCallback(
    async (file: File, afterBlockId: string | null) => {
      if (isFile) {
        setNotice('单文件文档不支持插图。')
        return
      }
      // 先存进包里拿到资源 ID，再插块。这一步也走队列，版本号不会乱
      let assetId = ''
      await commit(`asset:${file.name}`, async (version) => {
        const stored = await putAsset(workspace, documentId, file, version)
        assetId = stored.assetId
        return stored.snapshot
      })
      const parent = afterBlockId ? parentOf(treeRef.current, afterBlockId)?.id : undefined
      const image = makeNode('image', { ref: assetId })
      setTreeSync((prev) => (afterBlockId ? insertAfter(prev, afterBlockId, image) : [...prev, image]))
      void commit(
        `insert:${image.id}`,
        persistStep((version) =>
          api.insertBlock(workspace, documentId, { parent, after: afterBlockId ?? undefined }, image, version),
        ),
      )
    },
    [isFile, commit, persistStep, workspace, documentId, setTreeSync],
  )

  const { handleEditorPaste, handleEditorDrop } = useImageHandlers({
    readonly,
    insertImage: (file, afterBlockId) => {
      insertImage(file, afterBlockId).catch(() => {
        // 存不进去时 commit 已经报过错
      })
    },
  })

  // ─── 键盘 ────────────────────────────────────────────────────

  const handleEditorKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      // 标题框里的按键不是对正文树的编辑（Ctrl+Z 之类交给输入框自己）
      if ((e.target as HTMLElement).closest('.wem-editor-title')) return
      if ((e.ctrlKey || e.metaKey) && e.key === 'z' && !e.shiftKey) {
        e.preventDefault()
        handleUndo()
        return
      }
      if (
        ((e.ctrlKey || e.metaKey) && e.key === 'z' && e.shiftKey) ||
        ((e.ctrlKey || e.metaKey) && e.key === 'y')
      ) {
        e.preventDefault()
        handleRedo()
        return
      }
      // 全选所有块。只有一个块时交给浏览器自己
      if ((e.ctrlKey || e.metaKey) && e.key === 'a') {
        const flat = flattenTree(treeRef.current)
        if (flat.length < 2) return
        const first = flat[0]
        const last = flat[flat.length - 1]
        e.preventDefault()
        handleSelectionChange({
          anchorBlockId: first.id,
          anchorOffset: 0,
          focusBlockId: last.id,
          focusOffset: (last.content ?? '').length,
        })
        return
      }
      // Ctrl+C：块级选中时复制选中块的 Markdown（文字选区照旧走浏览器）。块写成文字在内核
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'c' && blockRangeRef.current) {
        const root = treeRef.current
        const { anchor, extent } = blockRangeRef.current
        e.preventDefault()
        api
          .blocksToMarkdown(root.slice(anchor, extent + 1))
          .then((markdown) => navigator.clipboard.writeText(markdown))
          .catch(() => {})
        return
      }
      // Esc 阶梯（照 SiYuan）：跨块文字选区 → 块级选中 → 清选中 → 当前块进入块级选中
      if (e.key === 'Escape') {
        if (selectionRef.current) {
          e.preventDefault()
          const root = treeRef.current
          const ids = getSelectedBlockIdsSet(root, selectionRef.current)
          const indices = root.map((block, index) => (ids.has(block.id) ? index : -1)).filter((index) => index >= 0)
          clearSelectionRef.current()
          if (indices.length > 0) applyBlockRange(Math.min(...indices), Math.max(...indices))
          return
        }
        if (blockRangeRef.current) {
          e.preventDefault()
          clearBlockSelection()
          return
        }
        const cursor = getCursorPosition()
        const root = treeRef.current
        const index = root.findIndex((block) => block.id === cursor?.blockId)
        if (index >= 0) {
          e.preventDefault()
          applyBlockRange(index, index)
        }
      }
    },
    [handleUndo, handleRedo, handleSelectionChange, applyBlockRange, clearBlockSelection],
  )

  // ─── 点空白处 ────────────────────────────────────────────────

  const creatingBlankBlockRef = useRef(false)

  const createParagraphFromBlank = useCallback(() => {
    if (readonly || creatingBlankBlockRef.current) return
    creatingBlankBlockRef.current = true
    const last = treeRef.current.at(-1)
    if (last) {
      runCommand((context) => executeAddBlockAfter(context, last.id))
    } else {
      // 空文档：在根下放第一个段落
      runCommand((context) => {
        const paragraph = makeNode('paragraph', { content: '' })
        context.setTreeSync((prev) => [...prev, paragraph])
        context.commit(`insert:${paragraph.id}`, (version) =>
          api.insertBlock(context.workspace, context.documentId, {}, paragraph, version),
        )
      })
      requestAnimationFrame(() => {
        const first = treeRef.current[0]
        if (first) focusBlock(first.id, 0)
      })
    }
    creatingBlankBlockRef.current = false
  }, [readonly, runCommand])

  const handleEditorClick = useCallback(
    (e: React.MouseEvent) => {
      if (readonly) return
      if ((e.target as HTMLElement).closest('[data-block-id]')) return
      // 跨块选区刚结束时的点击落在公共祖先上，不算点到空白
      if (crossBlockSelectionRef.current) {
        crossBlockSelectionRef.current = false
        return
      }
      // 只有点到最后一个块下面的空白才算
      const editorEl = e.currentTarget as HTMLElement
      const blockTree = editorEl.querySelector('.wem-block-tree')
      if (blockTree?.lastElementChild) {
        const lastRect = blockTree.lastElementChild.getBoundingClientRect()
        if (e.clientY < lastRect.bottom) return
      }
      createParagraphFromBlank()
    },
    [readonly, createParagraphFromBlank],
  )

  // ─── 块的悬浮动作与右键菜单 ──────────────────────────────────

  // 给 BlockActionLayer 的动作集：右键菜单里全部列出；编辑器没有要浮在角上的按钮
  const blockActions = useMemo<BlockLayerAction[]>(
    () => [
      {
        id: 'copy',
        label: '复制',
        shortcut: 'Ctrl+C',
        run: (block) => {
          api
            .blocksToMarkdown([block])
            .then((markdown) => navigator.clipboard.writeText(markdown))
            .catch(() => {})
        },
      },
      {
        id: 'cut',
        label: '剪切',
        shortcut: 'Ctrl+X',
        run: (block) => {
          api
            .blocksToMarkdown([block])
            .then((markdown) => navigator.clipboard.writeText(markdown))
            .catch(() => {})
          handleAction({ type: 'delete', blockId: block.id })
        },
      },
      {
        id: 'copy-id',
        label: '复制块 ID',
        run: (block) => {
          navigator.clipboard.writeText(block.id).catch(() => {})
        },
      },
      {
        id: 'duplicate',
        label: '复制为副本',
        run: (block) => runCommand((context) => executeDuplicate(context, block.id)),
      },
      {
        id: 'convert',
        label: '转换为…',
        items: (block) =>
          convertTargets(block).map((target) => ({
            id: `convert-${target.blockType}-${String(target.props?.level ?? '')}`,
            label: target.label,
            run: (current) =>
              handleAction({
                type: 'convert-block',
                blockId: current.id,
                content: current.content ?? '',
                blockType: target.blockType,
                ...(target.props ? { props: target.props } : {}),
              }),
          })),
      },
      {
        // 行内格式要这一块里有选中的文字才画：没有选区、跨块的选区都做不了，整项不出现
        id: 'format',
        label: '格式',
        items: (block) =>
          INLINE_FORMATS.map((format) => ({
            id: `format-${format.id}`,
            label: format.label,
            shortcut: format.shortcut,
            when: () => !readonly && canFormatBlock(block.id),
            run: () => {
              const markdown = applyInlineFormat(format, block.id)
              if (markdown !== null) handleContentChange(block.id, markdown)
            },
          })),
      },
      {
        id: 'delete',
        label: '删除',
        shortcut: 'Del',
        danger: true,
        run: (block) => handleAction({ type: 'delete', blockId: block.id }),
      },
    ],
    [handleAction, runCommand, handleContentChange, readonly],
  )

  // ─── 斜杠菜单 ────────────────────────────────────────────────

  const handleSlashSelect = useCallback(
    (item: SlashMenuItem, blockId: string, slashOffset: number, filterLen: number) => {
      if (!findBlockById(treeRef.current, blockId)) return
      const el = findEditable(blockId)
      if (!el) return
      const content = slashCommandContent(el, slashOffset, filterLen)
      handleAction({
        type: 'convert-block',
        blockId,
        content,
        blockType: item.blockType,
        ...(item.props ? { props: item.props } : {}),
      })
      setTimeout(() => focusBlock(blockId, 0), 0)
    },
    [handleAction],
  )

  const handleToggleCollapse = useCallback((blockId: string) => {
    setCollapsedIds((prev) => {
      const next = new Set(prev)
      if (next.has(blockId)) next.delete(blockId)
      else next.add(blockId)
      return next
    })
  }, [])

  // ─── 渲染 ────────────────────────────────────────────────────

  if (!loaded) {
    return <div className="wem-editor-root wem-editor-loading">加载中…</div>
  }
  if (gone) {
    return (
      <div className="wem-editor-root py-12 text-center text-muted-foreground">
        这篇文档已经被删掉了。
      </div>
    )
  }

  return (
    <SlashMenuProvider>
      <HeadingNumberingProvider map={headingNumberMap}>
        <div
            ref={rootRef}
            className="wem-editor-root"
            onClick={handleEditorClick}
            onKeyDown={handleEditorKeyDown}
            onPaste={handleEditorPaste}
            onDrop={handleEditorDrop}
            onFocusCapture={handleEditorFocusIn}
            {...selectionHandlers}
          >
            <input
              className="wem-editor-title text-3xl font-bold mb-8 w-full bg-transparent outline-none placeholder:text-muted-foreground"
              value={titleDraft}
              placeholder="无标题"
              spellCheck={false}
              readOnly={readonly}
              onChange={(e) => setTitleDraft(e.target.value)}
              onMouseDown={(e) => e.stopPropagation()}
              onBlur={commitTitle}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.currentTarget.blur()
              }}
            />
            {notice && (
              <div
                role="status"
                className="mx-4 mb-2 flex items-center gap-3 rounded border border-border bg-muted px-3 py-2 text-sm text-muted-foreground"
              >
                <span className="flex-1">{notice}</span>
                <button className="underline" onClick={() => setNotice(null)}>
                  知道了
                </button>
              </div>
            )}
            <BlockTreeRenderer
              blocks={tree}
              readonly={readonly}
              placeholder={placeholder}
              collapsedIds={collapsedIds}
              selectedBlockIds={selectedBlockIds}
              dragState={dragState}
              dragHandlers={dragHandlers}
              onToggleCollapse={handleToggleCollapse}
              onContentChange={handleContentChange}
              onAction={handleAction}
              actions={blockActions}
              onCancelBlock={clearBlockSelection}
            />
        </div>
        <SlashCommandMenu onSelect={handleSlashSelect} />
        <InlineToolbar onContentChange={handleContentChange} />
        <MathEditPopup onContentChange={handleContentChange} />
      </HeadingNumberingProvider>
    </SlashMenuProvider>
  )
}

/**
 * 整棵树换成另一棵之后，正文变了的那几块文字块要把 contentEditable 里的 DOM 也换掉：
 * 它不受 React 控制，组件只在块 id 变化时写一次，不换的话界面上还是旧字，接着打字会把旧字写回去。
 * 代码块、表格自己盯着 content，不在这里管；第一次打开时整棵树都是新的，挂载那一下写过，也不用管。
 */
function syncChangedText(before: BlockNodeView[], after: BlockNodeView[]): void {
  if (before.length === 0) return
  const previous = new Map(flattenTree(before).map((block) => [block.id, block.content ?? ''] as const))
  for (const block of flattenTree(after)) {
    if (previous.get(block.id) !== (block.content ?? '')) syncBlockContent(block.id, block.content ?? '')
  }
}

/** 这块能转成哪些类型：代码块只能转回段落；其余的都能转，只是不列自己（标题按级别比） */
function convertTargets(block: BlockNodeView): { label: string; blockType: BlockType; props?: Record<string, unknown> }[] {
  const heading = (level: number) => ({ label: `标题 ${level}`, blockType: 'heading' as const, props: { level } })
  const all = [
    { label: '段落', blockType: 'paragraph' as const },
    ...[1, 2, 3, 4, 5, 6].map(heading),
    { label: '无序列表', blockType: 'list' as const, props: { ordered: false } },
    { label: '有序列表', blockType: 'list' as const, props: { ordered: true } },
    { label: '引用块', blockType: 'blockquote' as const },
    { label: '提示框', blockType: 'callout' as const },
    { label: '代码块', blockType: 'code_block' as const, props: { language: 'plaintext' } },
    { label: '公式块', blockType: 'math_block' as const },
    { label: '表格', blockType: 'table' as const },
  ]
  const targets = block.type === 'code_block' ? all.slice(0, 1) : all
  return targets.filter((target) => {
    if (target.blockType !== block.type) return true
    if (target.blockType === 'heading' && block.type === 'heading') return target.props?.level !== headingLevel(block)
    return false
  })
}
