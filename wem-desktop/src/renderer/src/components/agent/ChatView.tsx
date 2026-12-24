/**
 * ChatView — 对话共享渲染层的外壳与输入区（纯展示，props 驱动）
 *
 * 助手面板与文件夹面板的对话 UI 是同一套：消息流容器（跟随滚动）、一体输入卡
 * （@ 引用 / ↑ 历史 / 命令浮层 + 底栏的模型与思考档位）。一条消息的渲染在
 * EntryView.tsx，审批卡、提问面板、上下文用量条各在自己的文件。
 * 会话生命周期的差异（单会话 vs 多会话）由容器组件（AssistantPanel /
 * FolderChatPanel）通过 header 与回调注入。
 *
 * 草稿在容器的分片里（draft，跟着会话走）；本组件只持浮层开合与滚动跟随这类瞬时态——
 * 切标签就是换一份面板，瞬时态不跨会话带。
 */
import { Fragment, useState, useEffect, useLayoutEffect, useCallback, useRef, useMemo } from 'react'
import type { ReactNode } from 'react'
import {
  Check, Loader2,
  Square, FileText, AtSign, Brain, Cpu, Sparkles, History,
  Plus, ShieldCheck, ArrowUp, ArrowDown,
} from 'lucide-react'
import {
  type SessionContext,
  type Entry,
  type ThinkingLevel,
  THINKING_OPTIONS,
  readinessLine,
} from '@/stores/chat'
import { ApprovalCard } from './ApprovalCard'
import { ContextMeter } from './ContextMeter'
import { EntryView } from './EntryView'
import { QuestionPanel } from './QuestionPanel'
import { loadInputHistory, pushInputHistory, saveInputHistory } from './inputHistory'
import type { ChatCommand } from './slashCommands'
import type { ApprovalDecision } from '@/api/agent'
import type { QuestionAnswerView } from '@/api/generated/QuestionAnswerView'
import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { listDocuments } from '@/api/knowledge'
import { listDir, showOpenDialog, isElectron } from '@/api/fs'
import { modelMatches } from '@/api/agent'
import type { DocumentSummary } from '@/api/generated/DocumentSummary'
import {
  type FollowSignal,
  isOwnWrite,
  nextFollowing,
  scrollGeometry,
  stickScrollTop,
} from './followIntent'
// ─── Props ─────────────────────────────────────────────────────

export interface ChatViewProps {
  ctx: SessionContext
  /** 空态图标与用户消息配色按形态微调（助手 ✦ / 文件夹 ●） */
  variant: 'assistant' | 'folder'
  /** 头部（会话页壳已提供时不给，本组件就不画那一行） */
  header?: ReactNode
  /** / 命令清单（助手无 /new；ChatView 自处理 /model） */
  commands: ChatCommand[]
  models: string[]
  model: string
  thinking: ThinkingLevel
  /** 当前观察成员的装配自检发现：非空时在输入区上方列出「档位 + 原因」 */
  readiness: ReadinessFindingView[]
  /** 输入框草稿：存在分片的 draft 里，切到别的标签再切回来还在 */
  draft: string
  onDraftChange(text: string): void
  placeholder: string
  emptyTitle: string
  onSend(text: string): void
  onAbort(): void
  onApprove(decision: ApprovalDecision): void
  onAnswerQuestions(answers: QuestionAnswerView[] | null): void
  onToggleEntry(id: string): void
  /** 除 /model 外的命令分发（/new /compact /permissions /clear） */
  onCommand(name: string): void
  onSetModel(model: string): void
  onSetThinking(level: ThinkingLevel): void
  /** 每条消息后面额外挂的东西（会话流里的内联任务卡从这里来） */
  entryExtra?: (entry: Entry) => ReactNode
}

/**
 * 消息列宽：正文 14px 一行放 38 个汉字（38 × 14 = 532），加上右侧 36px 的复制钮位。
 * 中文字典一行 22–38 字，再宽读起来就开始丢行
 */
/** 一列 576px 减两侧 16px = 544px，14px 正文一行 38 个字（中文正文 22–38 字的范围里） */
const COLUMN_WIDTH = 'max-w-xl'

// ─── 主组件 ────────────────────────────────────────────────────

export function ChatView(props: ChatViewProps) {
  const {
    ctx, variant, header, commands, thinking, model, models, readiness, draft, onDraftChange,
    placeholder, emptyTitle, onSend, onAbort, onApprove, onAnswerQuestions, onToggleEntry,
    onCommand, onSetModel, onSetThinking, entryExtra,
  } = props
  const { entries, streaming, pendingApproval, pendingQuestions, activity, lastNotice, usage } = ctx
  const input = draft
  const currentModelEntry = models.find((entry) => modelMatches(entry, model)) ?? ''

  const [thinkingOpen, setThinkingOpen] = useState(false)
  const [modelOpen, setModelOpen] = useState(false)
  const dir = useFolderStore((s) => s.dir)
  const workspace = useWorkspaceStore((s) => s.current)
  const scrollRef = useRef<HTMLDivElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)

  /**
   * 要不要贴住底部。只有用户能改它：滚到离底不足阈值置真、离开置假、点「回到底部」置真。
   * 程序化滚动与内容变化都不改它（判定见 followIntent.ts）。
   */
  const [following, setFollowing] = useState(true)
  /** 上次程序化写入的 scrollTop：用来认出「这条 scroll 事件是我们自己造的」 */
  const writtenTopRef = useRef<number | null>(null)

  const onMessageScroll = useCallback(() => {
    const el = scrollRef.current
    if (el === null) return
    const written = writtenTopRef.current
    writtenTopRef.current = null
    const geometry = scrollGeometry(el)
    const signal: FollowSignal = isOwnWrite(geometry.scrollTop, written)
      ? { kind: 'programmatic-scroll' }
      : { kind: 'user-scroll', geometry }
    setFollowing((current) => nextFollowing(current, signal))
  }, [])

  /**
   * 跟随中贴底。不用 smooth：流式时每次追加都排一段动画，会叠成持续抖动；
   * 直接写 scrollTop 一帧到位。entries 的数组身份每次追加都会换，靠它触发。
   */
  useLayoutEffect(() => {
    const el = scrollRef.current
    if (el === null) return
    const top = stickScrollTop(following, scrollGeometry(el))
    if (top === null || el.scrollTop === top) return
    writtenTopRef.current = top
    el.scrollTop = top
  }, [following, entries, streaming])

  // textarea auto-grow
  useEffect(() => {
    const el = textareaRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 160)}px`
  }, [input])

  // ── 输入历史：↑ 在光标首行翻；localStorage 持久（形状校验与写入保护在 inputHistory.ts）──
  const [history, setHistory] = useState<string[]>(() => loadInputHistory(localStorage))
  const [historyIdx, setHistoryIdx] = useState(-1)
  const pushHistory = useCallback(
    (text: string) => {
      const next = pushInputHistory(history, text)
      setHistory(next)
      saveInputHistory(localStorage, next)
    },
    [history],
  )

  // ── 命令浮层（/ 前缀）──
  const cmdCandidates = useMemo(() => {
    if (!input.startsWith('/') || input.includes(' ')) return []
    return commands.filter((c) => c.name.startsWith(input))
  }, [input, commands])
  const [cmdSelected, setCmdSelected] = useState(0)
  /** 打了一个认不出的 / 命令：给一句提示，别让回车静默无反应 */
  const unknownCommand = input.startsWith('/') && !input.includes(' ') && cmdCandidates.length === 0

  // ── @ 引用浮层：检测光标前 @token；候选 = 知识库文档 + 文件夹文件 ──
  const [mentionQuery, setMentionQuery] = useState<string | null>(null)
  const [mentionSelected, setMentionSelected] = useState(0)
  const [docCandidates, setDocCandidates] = useState<{ workspace: string | null; docs: DocumentSummary[] } | null>(null)
  const [fileCandidates, setFileCandidates] = useState<string[]>([])

  // 这份候选不是当前工作空间的就当还没有，等着拉
  const workspaceDocs = useMemo(
    () => (docCandidates?.workspace === workspace ? docCandidates.docs : []),
    [docCandidates, workspace],
  )

  // 候选惰性加载（首次 @ 触发）：当前工作空间的文档拉一次；文件按当前文件夹拉
  useEffect(() => {
    if (mentionQuery === null || docCandidates?.workspace === workspace) return
    if (workspace !== null) {
      listDocuments(workspace)
        .then((docs) => setDocCandidates({ workspace, docs }))
        .catch(() => setDocCandidates({ workspace, docs: [] }))
    }
    // 文件候选走 daemon 的 fs.list：没打开文件夹就没有候选，不退回本地读盘
    if (dir !== null) {
      listDir(dir, '').then((listing) =>
        setFileCandidates(
          listing.entries.filter((entry) => !entry.is_directory).map((entry) => entry.name).slice(0, 50),
        ),
      ).catch(() => setFileCandidates([]))
    }
  }, [mentionQuery, docCandidates, workspace, dir])

  const mentionItems = useMemo(() => {
    if (mentionQuery === null) return []
    const q = mentionQuery.toLowerCase()
    const docs = workspaceDocs
      .filter((d) => !q || d.title.toLowerCase().includes(q))
      .slice(0, 6)
      .map((d) => ({ kind: 'doc' as const, label: d.title, insert: `@${d.title} ` }))
    const files = fileCandidates
      .filter((f) => !q || f.toLowerCase().includes(q))
      .slice(0, 6)
      .map((f) => ({ kind: 'file' as const, label: f, insert: `@${f} ` }))
    return [...docs, ...files]
  }, [mentionQuery, workspaceDocs, fileCandidates])

  /** 光标前检测 @token：返回 token 起始索引（无则 null），并驱动浮层状态 */
  const detectMention = useCallback((text: string, caret: number) => {
    const before = text.slice(0, caret)
    const m = before.match(/(^|\s)@([^\s@]*)$/)
    if (m) {
      // 候选列表跟着 query 变：选中项回到第一条（在事件里改，不用 effect 追状态）
      setMentionSelected(0)
      setMentionQuery(m[2])
      return caret - m[2].length - 1
    }
    setMentionQuery(null)
    return null
  }, [])

  const pickMention = useCallback((insert: string, tokenStart: number) => {
    const el = textareaRef.current
    const caret = el?.selectionStart ?? input.length
    onDraftChange(input.slice(0, tokenStart) + insert + input.slice(caret))
    setMentionQuery(null)
    // 光标落在插入后
    requestAnimationFrame(() => {
      const pos = tokenStart + insert.length
      el?.focus()
      el?.setSelectionRange(pos, pos)
    })
  }, [input, onDraftChange])

  /** 浮层里选中的那条引用插进输入框：Enter / Tab / 点一下都走这里 */
  const acceptMention = useCallback(() => {
    if (mentionQuery === null) return
    const item = mentionItems[Math.min(mentionSelected, mentionItems.length - 1)]
    if (item === undefined) return
    const caret = textareaRef.current?.selectionStart ?? input.length
    const start = detectMention(input, caret) ?? Math.max(0, caret - mentionQuery.length - 1)
    pickMention(item.insert, start)
  }, [mentionQuery, mentionItems, mentionSelected, input, detectMention, pickMention])

  const runCommand = useCallback(
    (name: string) => {
      onDraftChange('')
      // /model 打开输入栏里的模型选择；其余命令交给容器处理
      if (name === '/model') setModelOpen(true)
      else onCommand(name)
    },
    [onCommand, onDraftChange],
  )

  const handleSend = useCallback(() => {
    const text = input.trim()
    if (!text || streaming) return
    if (text.startsWith('/')) {
      if (commands.some((c) => c.name === text)) {
        runCommand(text)
      } else if (cmdCandidates.length > 0) {
        const hit = cmdCandidates[Math.min(cmdSelected, cmdCandidates.length - 1)]
        if (hit !== undefined) runCommand(hit.name)
      }
      return
    }
    if (mentionQuery !== null && mentionItems.length > 0) {
      // @ 浮层开着：Enter 是选引用而非发送
      acceptMention()
      return
    }
    onDraftChange('')
    setHistoryIdx(-1)
    pushHistory(text)
    onSend(text)
  }, [input, streaming, commands, cmdCandidates, cmdSelected, runCommand,
    mentionQuery, mentionItems, acceptMention, onDraftChange, pushHistory, onSend])

  const onTextareaKey = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      const el = e.currentTarget
      const caret = el.selectionStart
      const atFirstLine = !input.slice(0, caret).includes('\n')

      // @ 引用浮层激活：↑↓ 选择、Enter / Tab 确认、Esc 关闭
      if (mentionQuery !== null && mentionItems.length > 0) {
        if (e.key === 'ArrowUp') { e.preventDefault(); setMentionSelected((i) => Math.max(0, i - 1)); return }
        if (e.key === 'ArrowDown') { e.preventDefault(); setMentionSelected((i) => Math.min(mentionItems.length - 1, i + 1)); return }
        if (e.key === 'Tab') { e.preventDefault(); acceptMention(); return }
        if (e.key === 'Escape') { e.preventDefault(); setMentionQuery(null); return }
      }

      // 命令浮层激活：↑↓ 选择、Tab 补全
      if (cmdCandidates.length > 0) {
        if (e.key === 'ArrowUp') { e.preventDefault(); setCmdSelected((i) => Math.max(0, i - 1)); return }
        if (e.key === 'ArrowDown') { e.preventDefault(); setCmdSelected((i) => Math.min(cmdCandidates.length - 1, i + 1)); return }
        if (e.key === 'Tab') {
          e.preventDefault()
          onDraftChange((cmdCandidates[Math.min(cmdSelected, cmdCandidates.length - 1)]?.name ?? '') + ' ')
          return
        }
      }

      // 输入历史：光标在首行时 ↑↓ 翻
      if (e.key === 'ArrowUp' && atFirstLine && history.length > 0) {
        e.preventDefault()
        const next = Math.min(historyIdx + 1, history.length - 1)
        setHistoryIdx(next)
        onDraftChange(history[history.length - 1 - next] ?? '')
        return
      }
      if (e.key === 'ArrowDown' && historyIdx >= 0) {
        e.preventDefault()
        const next = historyIdx - 1
        setHistoryIdx(next)
        onDraftChange(next < 0 ? '' : (history[history.length - 1 - next] ?? ''))
      }
    },
    [input, cmdCandidates, cmdSelected, mentionQuery, mentionItems, historyIdx, history, acceptMention, onDraftChange],
  )

  const onTextareaChange = useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => {
      setCmdSelected(0)
      onDraftChange(e.target.value)
      detectMention(e.target.value, e.target.selectionStart)
    },
    [detectMention, onDraftChange],
  )

  /** 「+」引用文件：系统对话框选文件路径，光标处插入 @引用 */
  const pickFileToMention = useCallback(async () => {
    if (!isElectron()) return
    let picked: string | null = null
    try {
      picked = await showOpenDialog('file')
    } catch {
      return
    }
    if (!picked) return
    const el = textareaRef.current
    const caret = el?.selectionStart ?? input.length
    const token = `@${picked} `
    onDraftChange(input.slice(0, caret) + token + input.slice(caret))
    setMentionQuery(null)
    requestAnimationFrame(() => {
      el?.focus()
      el?.setSelectionRange(caret + token.length, caret + token.length)
    })
  }, [input, onDraftChange])

  return (
    <div className="flex h-full flex-col bg-background">
      {/* 头部（容器注入：文件夹 = 会话切换器；助手 = 标识） */}
      <div className="flex shrink-0 items-center px-2 pt-2 pb-1">
        {header}
      </div>

      {/* 消息流：跟随意图由用户决定；不跟随时浮出「回到底部」 */}
      <div className="relative flex-1 min-h-0">
        {/* scrollbar-gutter: stable——滚动条出现时不挤掉 8px，消息列不左右跳 */}
        <div ref={scrollRef} onScroll={onMessageScroll} className="h-full overflow-y-auto px-6 pt-4 pb-10 [scrollbar-gutter:stable]">
          {entries.length === 0 && !streaming && (
            <div className="flex flex-col items-center justify-center h-full text-center gap-3">
              <div className="w-12 h-12 rounded-lg bg-primary/10 flex items-center justify-center">
                {variant === 'assistant'
                  ? <Sparkles className="h-6 w-6 text-primary" />
                  : <History className="h-6 w-6 text-primary" />}
              </div>
              <div>
                <p className="text-sm font-medium text-foreground">{emptyTitle}</p>
              </div>
            </div>
          )}
          {/* 消息流是内容，整页默认不可选中（见 index.css），这里标回来 */}
          <div className={`chat-entries select-text mx-auto w-full ${COLUMN_WIDTH}`}>
            {entries.map((entry, index) => (
              <Fragment key={entry.id}>
                <EntryView
                  entry={entry}
                  active={streaming && index === entries.length - 1 && entry.kind === 'assistant'}
                  onToggle={onToggleEntry}
                />
                {entryExtra?.(entry)}
              </Fragment>
            ))}
            {lastNotice && (
              <div className="ml-6 text-xs text-muted-foreground whitespace-pre-wrap bg-muted/40 rounded-md p-2">
                {lastNotice}
              </div>
            )}
            {/* 进行时状态行（当前动作；纯文本流式段只留光标） */}
            {streaming && (activity || entries[entries.length - 1]?.kind !== 'assistant') && (
              <div className="flex items-center gap-2 text-xs text-muted-foreground py-1">
                <Loader2 className="h-3 w-3 animate-spin" />
                <span>{activity ?? '思考中…'}</span>
              </div>
            )}
          </div>
        </div>
        {!following && (
          <Button
            variant="outline"
            size="xs"
            onClick={() => setFollowing(true)}
            title="回到底部并继续跟随新消息"
            className="absolute bottom-3 left-1/2 -translate-x-1/2 rounded-full text-muted-foreground shadow-sm hover:text-foreground"
          >
            <ArrowDown /> 回到底部
          </Button>
        )}
      </div>

      {/* 审批卡 */}
      {pendingApproval && <ApprovalCard approval={pendingApproval} onApprove={onApprove} />}

      {pendingQuestions.length > 0 && (
        <QuestionPanel
          // 换了一组问题就整个重来：上一组勾的、填的不带过来
          key={pendingQuestions.map((question) => question.id).join(',')}
          questions={pendingQuestions}
          onAnswer={onAnswerQuestions}
        />
      )}

      {/* 装配自检：跑不起来或第一次用到那一块才会碰壁的原因，挂在输入区上方 */}
      {readiness.length > 0 && (
        <div
          role="status"
          className="mx-3 mb-2 shrink-0 space-y-1 rounded-md bg-warning/10 px-3 py-2 text-xs"
        >
          <div className="flex items-center gap-1 text-warning">
            <span aria-hidden>⚠</span>
            <span>装配自检有发现</span>
          </div>
          {readiness.map((finding, index) => (
            <p
              key={index}
              className={finding.level === 'error' ? 'text-danger' : 'text-warning'}
            >
              {readinessLine(finding)}
            </p>
          ))}
        </div>
      )}

      {/* 输入区：与消息列同宽，两侧留白相等 */}
      <div className={`shrink-0 space-y-1 px-6 pt-2 pb-4 mx-auto w-full ${COLUMN_WIDTH}`}>
        {/* @ 引用浮层（贴输入框上方） */}
        {mentionQuery !== null && mentionItems.length > 0 && (
          <div className="overflow-hidden rounded-md border border-border-subtle bg-surface-raised shadow-md">
            {mentionItems.map((item, i) => (
              <Button
                key={`${item.kind}-${item.label}`}
                variant="ghost"
                size="xs"
                onMouseDown={(e) => {
                  e.preventDefault()
                  const caret = textareaRef.current?.selectionStart ?? input.length
                  const start = detectMention(input, caret)
                    ?? Math.max(0, caret - mentionQuery.length - 1)
                  pickMention(item.insert, start)
                }}
                onMouseEnter={() => setMentionSelected(i)}
                className={`w-full h-auto justify-start gap-2 rounded-none px-3 py-2 text-left text-xs font-normal ${
                  i === mentionSelected ? 'bg-accent text-foreground' : ''
                }`}
              >
                {item.kind === 'doc'
                  ? <FileText className="h-3 w-3 shrink-0 text-muted-foreground" />
                  : <AtSign className="h-3 w-3 shrink-0 text-muted-foreground" />}
                <span className="truncate">{item.label}</span>
                <span className="ml-auto text-xs text-muted-foreground shrink-0">
                  {item.kind === 'doc' ? '文档' : '文件'}
                </span>
              </Button>
            ))}
          </div>
        )}

        {/* 命令浮层 */}
        {cmdCandidates.length > 0 && (
          <div className="overflow-hidden rounded-md border border-border-subtle bg-surface-raised shadow-md">
            {cmdCandidates.map((c, i) => (
              <Button
                key={c.name}
                variant="ghost"
                size="xs"
                onMouseDown={(e) => { e.preventDefault(); runCommand(c.name) }}
                onMouseEnter={() => setCmdSelected(i)}
                className={`w-full h-auto justify-start gap-3 rounded-none px-3 py-2 text-left text-xs font-normal ${
                  i === cmdSelected ? 'bg-accent text-foreground' : ''
                }`}
              >
                <span className="w-24 shrink-0 font-mono">{c.name}</span>
                <span className="text-muted-foreground truncate">{c.desc}</span>
              </Button>
            ))}
          </div>
        )}

        {/* 认不出的 / 命令：说清楚，不让回车石沉大海 */}
        {unknownCommand && (
          <div role="status" className="rounded-md bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
            没有这个命令。可用：{commands.map((c) => c.name).join('、')}
          </div>
        )}

        {/* 一体输入卡：textarea + 底栏（+ 引用 / 完全访问 · 模型 / 思考 / 用量 / ↑ 发送）。
            边界只在输入框上留一圈低对比的线，聚焦态靠底色与 ring，不加粗描边 */}
        <div className="rounded-lg border border-border-subtle bg-muted/20 px-3 pt-3 pb-2 transition-colors focus-within:bg-background focus-within:ring-2 focus-within:ring-ring/20">
          <div className="flex items-end gap-2">
            <textarea
              ref={textareaRef}
              value={input}
              onChange={onTextareaChange}
              onKeyDown={(e) => {
                // 输入法组合态里的按键（回车确认候选词、方向键挑候选）不是给输入框的
                if (e.nativeEvent.isComposing) return
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault()
                  handleSend()
                  return
                }
                onTextareaKey(e)
              }}
              placeholder={placeholder}
              rows={1}
              className="flex-1 rounded-sm bg-transparent text-sm outline-none resize-none placeholder:text-subtle-foreground max-h-40 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
            />
          </div>

          {/* 底栏：左 = 引用与权限态；右 = 用量 + 模型/思考 + 发送（与输入区之间只留间距，不画线） */}
          <div className="flex items-center gap-2 pt-2 mt-1">
            {isElectron() && (
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => void pickFileToMention()}
                title="引用文件"
                className="text-muted-foreground"
              >
                <Plus className="h-4 w-4" />
              </Button>
            )}
            <span
              className="flex shrink-0 items-center gap-1 rounded-md bg-warning/10 px-2 py-1 text-xs text-warning"
              title="Bypass 模式：跳过 ask 规则，deny 与 Forbid 仍生效"
            >
              <ShieldCheck className="h-3 w-3" />
              完全访问
            </span>

            <div className="ml-auto flex items-center gap-2 min-w-0">
              {usage && usage.max > 0 && <ContextMeter used={usage.used} max={usage.max} />}

              {/* 模型：这句话会用哪个模型发出去；/model 也开这里 */}
              <Popover open={modelOpen} onOpenChange={setModelOpen}>
                <PopoverTrigger
                  title="切换模型"
                  className="flex max-w-40 shrink-0 cursor-pointer items-center gap-1 rounded-md bg-muted/40 px-2 py-1 text-xs transition-colors hover:bg-muted/60"
                >
                  <Cpu className="h-3 w-3 shrink-0 text-muted-foreground" />
                  <span className="truncate">{currentModelEntry || model || '未配置模型'}</span>
                </PopoverTrigger>
                <PopoverContent align="end" className="max-h-48 w-56 gap-0 overflow-y-auto p-1">
                  {models.length === 0 ? (
                    <p className="px-2 py-2 text-xs text-muted-foreground">没有可用模型</p>
                  ) : (
                    models.map((candidate) => (
                      <Button
                        key={candidate}
                        variant="ghost"
                        size="xs"
                        onClick={() => {
                          setModelOpen(false)
                          onSetModel(candidate)
                        }}
                        className={`w-full h-auto justify-start rounded-md px-2 py-2 text-left text-xs font-normal ${
                          modelMatches(candidate, model) ? 'font-medium text-primary' : 'text-foreground'
                        }`}
                      >
                        {candidate}
                      </Button>
                    ))
                  )}
                </PopoverContent>
              </Popover>

              <Popover open={thinkingOpen} onOpenChange={setThinkingOpen}>
                <PopoverTrigger
                  title="思考强度"
                  className="flex shrink-0 cursor-pointer items-center gap-1 rounded-md bg-muted/40 px-2 py-1 text-xs transition-colors hover:bg-muted/60"
                >
                  <Brain className="h-3 w-3 text-muted-foreground" />
                  {THINKING_OPTIONS.find((o) => o.value === thinking)?.label ?? '默认'}
                </PopoverTrigger>
                <PopoverContent align="end" className="w-32 gap-0 p-1">
                  {THINKING_OPTIONS.map((o) => (
                    <Button
                      key={o.value}
                      variant="ghost"
                      size="xs"
                      onClick={() => { setThinkingOpen(false); onSetThinking(o.value) }}
                      className={`w-full h-auto justify-between rounded-md px-2 py-2 text-left text-xs font-normal ${
                        o.value === thinking ? 'font-medium text-primary' : 'text-foreground'
                      }`}
                    >
                      {o.label}
                      {o.value === thinking && <Check className="h-3 w-3" />}
                    </Button>
                  ))}
                </PopoverContent>
              </Popover>

              {/* 圆形发送/停止（↑） */}
              {streaming ? (
                <Button
                  onClick={onAbort}
                  variant="destructive"
                  size="icon"
                  title="停止"
                  className="rounded-full"
                >
                  <Square className="size-3 fill-current" />
                </Button>
              ) : (
                <Button
                  onClick={handleSend}
                  disabled={!input.trim()}
                  size="icon"
                  title="发送"
                  className="rounded-full"
                >
                  <ArrowUp className="h-4 w-4" />
                </Button>
              )}
            </div>
          </div>
        </div>

        {/* 快捷键提示行 */}
        <div className="flex items-center gap-2 px-1 text-xs text-muted-foreground">
          <span>Enter 发送</span>
          <span>·</span>
          <span>Shift+Enter 换行</span>
          <span>·</span>
          <span>↑ 历史</span>
          <span>·</span>
          <span>@ 引用{dir ? '文档/文件' : '文档'}</span>
          <span>·</span>
          <span>/ 命令</span>
        </div>
      </div>
    </div>
  )
}
