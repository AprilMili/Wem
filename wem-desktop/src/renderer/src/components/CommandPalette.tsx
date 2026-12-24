/**
 * CommandPalette — 命令面板（Cmd+K，VS Code/Codex 范式）
 *
 * Cmd+K 打开全局命令面板：搜索命令 + 搜索/打开文档 + 新建文档。
 * 命令可以是异步的（新建文档、打开最近会话）：失败时面板不关，底下给一行原因，可以再试。
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { FilePlus, FileText, Loader2, MessagesSquare, Search, Sparkles, SquareTerminal } from 'lucide-react'
import * as knowledgeApi from '@/api/knowledge'
import { ASSISTANT_TAB_ID } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useFolderStore } from '@/stores/folderStore'
import { isTerminalAvailable, openTerminalTab } from '@/components/terminal/openTerminalTab'
import { openLatestChat } from '@/lib/newChat'
import { clampSelection, filterByLabel, stepSelection } from '@/lib/commandList'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'

/** 最近聚焦过的控件：Ctrl+K 没有触发按钮，Esc 关掉时回到它（已卸载的就不回） */
let lastFocused: HTMLElement | null = null
if (typeof document !== 'undefined') {
  document.addEventListener('focusin', (event) => {
    if (!(event.target instanceof HTMLElement)) return
    if (event.target.closest('[aria-label="命令面板"]') !== null) return
    lastFocused = event.target
  })
}

interface Command {
  id: string
  label: string
  icon: React.ComponentType<{ className?: string }>
  action: () => void | Promise<void>
  hint?: string
}

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function CommandPalette({
  open,
  onClose,
}: {
  open: boolean
  onClose: () => void
}) {
  const [query, setQuery] = useState('')
  const [selectedIndex, setSelectedIndex] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [running, setRunning] = useState(false)
  // 记录上次打开状态：open 由 false→true 时在渲染期重置输入态（官方模式，无级联渲染）
  const [wasOpen, setWasOpen] = useState(open)
  if (wasOpen !== open) {
    setWasOpen(open)
    if (open) {
      setQuery('')
      setSelectedIndex(0)
      setError(null)
    }
  }
  const inputRef = useRef<HTMLInputElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const panelRef = useRef<HTMLDivElement>(null)
  /** 正在跑的命令：连续回车/连点只执行一次 */
  const runningRef = useRef(false)

  const openTab = useWindowStore((s) => s.openTab)
  const workspace = useWorkspaceStore((s) => s.current)
  const workspaceRoot = useWorkspaceStore((s) => s.root)
  const folder = useFolderStore((s) => s.dir)

  // 列出来的文档和它们所在的工作空间；换工作空间后旧的那份不显示
  const [docList, setDocList] = useState<{ workspace: string | null; docs: DocumentSummary[] }>({
    workspace: null,
    docs: [],
  })
  const docs = useMemo(() => (docList.workspace === workspace ? docList.docs : []), [docList, workspace])

  // 打开时拉取当前工作空间的文档列表（外部系统订阅，setState 在回调里 = 合法）
  useEffect(() => {
    if (!open || !workspace) return
    let cancelled = false
    knowledgeApi
      .listDocuments(workspace)
      .then((next) => {
        if (!cancelled) setDocList({ workspace, docs: next })
      })
      .catch(() => {
        // 文档搜不出来不影响内置命令；不在这里弹错（命令本身执行失败才是错误）
      })
    return () => { cancelled = true }
  }, [open, workspace])

  // 打开时把焦点放回搜索框；关掉（Esc / 遮罩 / 执行完）把焦点还给打开前的控件
  useEffect(() => {
    if (!open) return
    const active = document.activeElement
    const opener =
      active instanceof HTMLElement && active !== document.body && active.closest('[aria-label="命令面板"]') === null
        ? active
        : lastFocused
    inputRef.current?.focus()
    return () => {
      if (opener !== null && opener.isConnected) opener.focus({ preventScroll: true })
    }
  }, [open])

  // 焦点跑到面板外（比如点了列表空白处）时 Esc 也要能关
  useEffect(() => {
    if (!open) return
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !event.defaultPrevented) {
        event.preventDefault()
        onClose()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onClose])

  const handleCreateDoc = useCallback(async (target: string): Promise<void> => {
    const { document: doc } = await knowledgeApi.createDocument(target, '无标题文档')
    openTab({
      id: doc.id,
      kind: 'note',
      title: doc.title || '无标题',
      documentId: doc.id,
      workspaceRoot: workspaceRoot ?? undefined,
    })
    onClose()
  }, [openTab, onClose, workspaceRoot])

  const handleOpenDoc = useCallback(
    (doc: DocumentSummary) => {
      openTab({
        id: doc.doc_id,
        kind: 'note',
        title: doc.title || '无标题',
        documentId: doc.doc_id,
        workspaceRoot: workspaceRoot ?? undefined,
      })
      onClose()
    },
    [openTab, onClose, workspaceRoot],
  )

  const commands: Command[] = useMemo(() => {
    // 对话入口
    const chatCmds: Command[] = [
      {
        id: 'chat-assistant',
        label: '助手（全局对话）',
        icon: Sparkles,
        hint: '对话',
        action: () => {
          openTab({ id: ASSISTANT_TAB_ID, kind: 'assistant', title: '助手' })
          onClose()
        },
      },
      {
        id: 'chat-session',
        label: '对话',
        icon: MessagesSquare,
        hint: '对话',
        action: async () => {
          await openLatestChat()
          onClose()
        },
      },
    ]
    // 没有打开的工作空间，就没有文档可建、可列
    const builtIn: Command[] = workspace
      ? [{ id: 'new-doc', label: '新建文档', icon: FilePlus, action: () => handleCreateDoc(workspace) }]
      : []
    // 终端要一个工作台文件夹（cwd）；没有工作台不列，纯浏览器调试没有终端桥也不列
    const terminalCmds: Command[] =
      folder !== null && isTerminalAvailable()
        ? [
            {
              id: 'new-terminal',
              label: '终端：在工作台新建',
              icon: SquareTerminal,
              hint: '终端',
              action: async () => {
                await openTerminalTab()
                onClose()
              },
            },
          ]
        : []
    const docCmds: Command[] = workspace
      ? docs.map((d) => ({
          id: `doc-${d.doc_id}`,
          label: d.title || '无标题',
          icon: FileText,
          action: () => handleOpenDoc(d),
          hint: '文档',
        }))
      : []
    return [...builtIn, ...chatCmds, ...terminalCmds, ...docCmds]
  }, [workspace, folder, docs, handleCreateDoc, handleOpenDoc, openTab, onClose])

  const filtered = useMemo(() => filterByLabel(commands, query), [commands, query])

  // 输入变化时重置选中项（渲染期调整 state，与 filtered 同步无级联）
  const [lastQuery, setLastQuery] = useState(query)
  if (lastQuery !== query) {
    setLastQuery(query)
    setSelectedIndex(0)
  }

  // 列表异步变短（文档晚回来、换工作空间）时选中项跟着夹回最后一项，而不是指到界外
  const activeIndex = clampSelection(selectedIndex, filtered.length)
  useEffect(() => {
    if (!open) return
    listRef.current?.querySelector<HTMLElement>('[data-active="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [open, activeIndex, filtered.length])

  const run = useCallback(
    async (command: Command | undefined): Promise<void> => {
      if (command === undefined || runningRef.current) return
      runningRef.current = true
      setRunning(true)
      setError(null)
      try {
        await command.action()
      } catch (cause) {
        // 失败留在面板里给人看：成功才由 action 自己 onClose，这里不清
        setError(`「${command.label}」失败：${describe(cause)}`)
      } finally {
        runningRef.current = false
        setRunning(false)
      }
    },
    [],
  )

  const handleKeyDown = useCallback(
    (event: React.KeyboardEvent) => {
      if (event.key === 'Tab') {
        // 面板是模态的（aria-modal）：Tab 在面板内循环，焦点不跑到后面的编辑器里
        const focusable = panelRef.current?.querySelectorAll<HTMLElement>(
          'input, button:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
        )
        if (focusable !== undefined && focusable.length > 0) {
          const first = focusable[0]
          const last = focusable[focusable.length - 1]
          const current = document.activeElement
          if (event.shiftKey && (current === first || !panelRef.current?.contains(current))) {
            event.preventDefault()
            last.focus()
          } else if (!event.shiftKey && (current === last || !panelRef.current?.contains(current))) {
            event.preventDefault()
            first.focus()
          }
        }
      } else if (event.key === 'ArrowDown') {
        event.preventDefault()
        setSelectedIndex((index) => stepSelection(clampSelection(index, filtered.length), 1, filtered.length))
      } else if (event.key === 'ArrowUp') {
        event.preventDefault()
        setSelectedIndex((index) => stepSelection(clampSelection(index, filtered.length), -1, filtered.length))
      } else if (event.key === 'Enter') {
        event.preventDefault()
        void run(filtered[activeIndex])
      } else if (event.key === 'Escape') {
        event.preventDefault()
        onClose()
      }
    },
    [filtered, activeIndex, run, onClose],
  )

  if (!open) return null

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-overlay pt-32"
      onClick={onClose}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-label="命令面板"
        className="w-full max-w-lg overflow-hidden rounded-md bg-surface-raised text-foreground shadow-md"
        onClick={(event) => event.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        {/* 搜索输入：焦点环画在整行上（focus-within）。输入框去了边框、占满这一行，环只包输入框会贴着文字；
            面板 overflow-hidden 裁掉外扩，所以用 ring-inset，环贴面板内沿走 */}
        <div className="flex items-center gap-2 px-3 py-2 focus-within:ring-2 focus-within:ring-ring focus-within:ring-inset">
          <Search className="h-4 w-4 shrink-0 text-muted-foreground" />
          <Input
            ref={inputRef}
            value={query}
            aria-label="命令或文档"
            placeholder="输入命令或搜索文档…"
            onChange={(event) => {
              setQuery(event.target.value)
              setError(null)
            }}
            className="h-7 flex-1 rounded-none border-0 bg-transparent px-0 text-sm shadow-none focus-visible:ring-0"
          />
          {running && <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />}
          <kbd className="shrink-0 rounded-sm bg-muted px-1.5 py-0.5 text-xs text-muted-foreground">Esc</kbd>
        </div>

        {/* 命令列表 */}
        <div ref={listRef} className="max-h-80 overflow-y-auto p-1">
          {filtered.map((cmd, i) => {
            const Icon = cmd.icon
            const isActive = i === activeIndex
            return (
              <Button
                key={cmd.id}
                type="button"
                variant="ghost"
                data-active={isActive ? 'true' : undefined}
                onMouseEnter={() => setSelectedIndex(i)}
                onClick={() => void run(cmd)}
                disabled={running}
                className={`h-auto w-full justify-start gap-3 rounded-sm px-3 py-2 text-sm font-normal ${
                  isActive ? 'bg-accent text-foreground' : 'text-muted-foreground'
                }`}
              >
                <Icon className="h-4 w-4 shrink-0" />
                <span className="min-w-0 flex-1 truncate">{cmd.label}</span>
                {cmd.hint !== undefined && (
                  <span className="shrink-0 text-xs font-normal text-muted-foreground">{cmd.hint}</span>
                )}
              </Button>
            )
          })}
          {filtered.length === 0 && (
            <p className="px-3 py-6 text-center text-sm text-muted-foreground">无匹配</p>
          )}
        </div>

        {/* 命令失败的反馈：留在面板底部，面板不关 */}
        {error !== null && (
          <p
            role="alert"
            className="mx-1 mb-1 select-text rounded-sm bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            {error}
          </p>
        )}
      </div>
    </div>
  )
}
