/**
 * ChatView — 对话共享渲染层（纯展示，props 驱动）
 *
 * 助手面板与文件夹面板的对话 UI 是同一套：消息流（D1 密度层次）、进行时
 * 状态行（D3）、一体输入卡（@ 引用 / ↑ 历史 / 命令浮层 + 底栏的模型、
 * 思考档位选择器与上下文用量）。会话生命周期的差异（单会话 vs 多会话）
 * 由容器组件（AssistantPanel / FolderChatPanel）通过 header 与回调注入。
 *
 * 状态全部在容器侧的 store（卸载/切 tab 不丢）；本组件只持输入态。
 */
import { Fragment, useState, useEffect, useLayoutEffect, useCallback, useRef, useMemo, memo } from 'react'
import type { ReactNode } from 'react'
import {
  ChevronRight, ChevronDown, Check, X, Loader2, Wrench,
  Square, Copy, FileText, AtSign, Brain, Cpu, Gauge, Sparkles, History,
  Plus, ShieldCheck, ArrowUp, ArrowDown,
} from 'lucide-react'
import {
  type SessionContext,
  type Entry,
  type ThinkingLevel,
  THINKING_OPTIONS,
  blocksText,
  readinessLine,
  thinkingText,
} from '@/stores/chat-kit'
import type { ApprovalDecision, QuestionAnswerView, UserQuestionView } from '@/api/types'
import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

import { useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { listDocuments } from '@/api/knowledge'
import { listDir, showOpenDialog, isElectron } from '@/api/fs'
import { modelMatches } from '@/api/agent'
import type { DocumentSummary } from '@/types/knowledge'
import {
  type FollowSignal,
  isOwnWrite,
  nextFollowing,
  scrollGeometry,
  stickScrollTop,
} from './followIntent'
import { BlockView } from './chatBlocks'
import { toolCardFor } from './toolCards'

// ─── Props ─────────────────────────────────────────────────────

export interface ChatCommand {
  name: string
  desc: string
}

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
  placeholder: string
  emptyTitle: string
  /** 空态补充说明；没有有用信息就不给（别写「开始你的第一次对话吧」这类） */
  emptyHint?: string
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

// ─── 主组件 ────────────────────────────────────────────────────

export function ChatView(props: ChatViewProps) {
  const { ctx, variant, header, commands, thinking, model, models, readiness } = props
  const { entries, streaming, pendingApproval, pendingQuestions, activity, lastNotice, usage } = ctx
  const currentModelEntry = models.find((entry) => modelMatches(entry, model)) ?? ''
  const [input, setInput] = useState('')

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

  // ── 输入历史：↑ 在光标首行翻；localStorage 持久 ──
  const historyRef = useRef<string[]>(
    (() => { try { return JSON.parse(localStorage.getItem('wem-input-history') ?? '[]') } catch { return [] } })(),
  )
  const [historyIdx, setHistoryIdx] = useState(-1)
  const pushHistory = useCallback((text: string) => {
    const h = historyRef.current.filter((t) => t !== text)
    h.push(text)
    if (h.length > 50) h.shift()
    historyRef.current = h
    localStorage.setItem('wem-input-history', JSON.stringify(h))
  }, [])

  // ── 命令浮层（/ 前缀）──
  const cmdCandidates = useMemo(() => {
    if (!input.startsWith('/') || input.includes(' ')) return []
    return commands.filter((c) => c.name.startsWith(input))
  }, [input, commands])
  const [cmdSelected, setCmdSelected] = useState(0)
  useEffect(() => setCmdSelected(0), [cmdCandidates.length])

  // ── @ 引用浮层：检测光标前 @token；候选 = 知识库文档 + 文件夹文件 ──
  const [mentionQuery, setMentionQuery] = useState<string | null>(null)
  const [mentionSelected, setMentionSelected] = useState(0)
  const [docCandidates, setDocCandidates] = useState<{ workspace: string | null; docs: DocumentSummary[] } | null>(null)
  const [fileCandidates, setFileCandidates] = useState<string[]>([])
  useEffect(() => setMentionSelected(0), [mentionQuery])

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
      setMentionQuery(m[2])
      return caret - m[2].length - 1
    }
    setMentionQuery(null)
    return null
  }, [])

  const pickMention = useCallback((insert: string, tokenStart: number) => {
    const el = textareaRef.current
    const caret = el?.selectionStart ?? input.length
    const next = input.slice(0, tokenStart) + insert + input.slice(caret)
    setInput(next)
    setMentionQuery(null)
    // 光标落在插入后
    requestAnimationFrame(() => {
      const pos = tokenStart + insert.length
      el?.focus()
      el?.setSelectionRange(pos, pos)
    })
  }, [input])

  const runCommand = useCallback(
    (name: string) => {
      setInput('')
      // /model 打开输入栏里的模型选择；其余命令交给容器处理
      if (name === '/model') setModelOpen(true)
      else props.onCommand(name)
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  )

  const handleSend = useCallback(async () => {
    const text = input.trim()
    if (!text || streaming) return
    if (text.startsWith('/')) {
      const known = commands.some((c) => c.name === text)
      if (known) {
        runCommand(text)
      } else if (cmdCandidates.length > 0) {
        runCommand(cmdCandidates[Math.min(cmdSelected, cmdCandidates.length - 1)].name)
      }
      return
    }
    if (mentionQuery !== null && mentionItems.length > 0) {
      // @ 浮层开着：Enter 是选引用而非发送
      const item = mentionItems[Math.min(mentionSelected, mentionItems.length - 1)]
      const caret = textareaRef.current?.selectionStart ?? input.length
      const start = detectMention(input, caret) ?? Math.max(0, caret - mentionQuery.length - 1)
      pickMention(item.insert, start)
      return
    }
    setInput('')
    setHistoryIdx(-1)
    pushHistory(text)
    props.onSend(text)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [input, streaming, commands, cmdCandidates, cmdSelected, runCommand,
    mentionQuery, mentionItems, mentionSelected, detectMention, pickMention, pushHistory])

  const onTextareaKey = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      const el = e.currentTarget
      const caret = el.selectionStart
      const atFirstLine = !input.slice(0, caret).includes('\n')

      // @ 引用浮层激活：↑↓ 选择、Enter/Tab 确认、Esc 关闭
      if (mentionQuery !== null && mentionItems.length > 0) {
        if (e.key === 'ArrowUp') { e.preventDefault(); setMentionSelected((i) => Math.max(0, i - 1)); return }
        if (e.key === 'ArrowDown') { e.preventDefault(); setMentionSelected((i) => Math.min(mentionItems.length - 1, i + 1)); return }
        if (e.key === 'Escape') { e.preventDefault(); setMentionQuery(null); return }
      }

      // 命令浮层激活：↑↓ 选择、Tab 补全
      if (cmdCandidates.length > 0) {
        if (e.key === 'ArrowUp') { e.preventDefault(); setCmdSelected((i) => Math.max(0, i - 1)); return }
        if (e.key === 'ArrowDown') { e.preventDefault(); setCmdSelected((i) => Math.min(cmdCandidates.length - 1, i + 1)); return }
        if (e.key === 'Tab') {
          e.preventDefault()
          setInput(cmdCandidates[Math.min(cmdSelected, cmdCandidates.length - 1)].name + ' ')
          return
        }
      }

      // 输入历史：光标在首行时 ↑↓ 翻
      if (e.key === 'ArrowUp' && atFirstLine && historyRef.current.length > 0) {
        e.preventDefault()
        const next = Math.min(historyIdx + 1, historyRef.current.length - 1)
        setHistoryIdx(next)
        setInput(historyRef.current[historyRef.current.length - 1 - next] ?? '')
        return
      }
      if (e.key === 'ArrowDown' && historyIdx >= 0) {
        e.preventDefault()
        const next = historyIdx - 1
        setHistoryIdx(next)
        setInput(next < 0 ? '' : historyRef.current[historyRef.current.length - 1 - next] ?? '')
      }
    },
    [input, cmdCandidates, cmdSelected, mentionQuery, mentionItems, historyIdx],
  )

  const onTextareaChange = useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => {
      setInput(e.target.value)
      detectMention(e.target.value, e.target.selectionStart)
    },
    [detectMention],
  )

  /** 「+」引用文件/目录：系统对话框选路径，光标处插入 @引用 */
  const pickFileToMention = useCallback(async () => {
    if (!isElectron()) return
    let picked: string | null = null
    try {
      picked = await showOpenDialog()
    } catch {
      return
    }
    if (!picked) return
    const el = textareaRef.current
    const caret = el?.selectionStart ?? input.length
    const token = `@${picked} `
    setInput(input.slice(0, caret) + token + input.slice(caret))
    setMentionQuery(null)
    requestAnimationFrame(() => {
      el?.focus()
      el?.setSelectionRange(caret + token.length, caret + token.length)
    })
  }, [input])

  return (
    <div className="flex h-full flex-col bg-background">
      {/* 头部（容器注入：文件夹 = 会话切换器；助手 = 标识） */}
      <div className="shrink-0 flex items-center px-2 py-2 border-b border-border">
        {header}
      </div>

      {/* 消息流：跟随意图由用户决定；不跟随时浮出「回到底部」 */}
      <div className="relative flex-1 min-h-0">
        <div ref={scrollRef} onScroll={onMessageScroll} className="h-full overflow-y-auto px-6 pt-4 pb-10">
          {entries.length === 0 && !streaming && (
            <div className="flex flex-col items-center justify-center h-full text-center gap-3">
              <div className="w-12 h-12 rounded-lg bg-primary/10 flex items-center justify-center">
                {variant === 'assistant'
                  ? <Sparkles className="h-6 w-6 text-primary" />
                  : <History className="h-6 w-6 text-primary" />}
              </div>
              <div>
                <p className="text-sm font-medium text-foreground">{props.emptyTitle}</p>
                {props.emptyHint !== undefined && (
                  <p className="text-xs text-muted-foreground mt-1 max-w-[260px]">{props.emptyHint}</p>
                )}
              </div>
            </div>
          )}
          {/* 消息流是内容，整页默认不可选中（见 index.css），这里标回来 */}
          <div className="chat-entries select-text mx-auto w-full max-w-[680px]">
            {entries.map((entry, index) => (
              <Fragment key={entry.id}>
                <EntryView
                  entry={entry}
                  active={streaming && index === entries.length - 1 && entry.kind === 'assistant'}
                  onToggle={props.onToggleEntry}
                />
                {props.entryExtra?.(entry)}
              </Fragment>
            ))}
            {lastNotice && (
              <div className="ml-6 text-xs text-muted-foreground whitespace-pre-wrap bg-muted/30 rounded-md p-2 border border-border/50">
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
          <button
            onClick={() => setFollowing(true)}
            title="回到底部并继续跟随新消息"
            className="absolute bottom-3 left-1/2 -translate-x-1/2 flex items-center gap-1 rounded-full border border-border bg-background/95 px-3 py-1 text-xs text-muted-foreground shadow-sm hover:text-foreground transition-colors cursor-pointer"
          >
            <ArrowDown className="h-3 w-3" /> 回到底部
          </button>
        )}
      </div>

      {/* 审批卡 */}
      {pendingApproval && (
        <div className="shrink-0 border-t border-border p-3 bg-muted/30">
          <div className="flex items-center gap-2 mb-1">
            <Wrench className="h-4 w-4 text-primary shrink-0" />
            <span className="text-sm font-medium">{pendingApproval.toolName}</span>
          </div>
          <p className="text-xs text-muted-foreground mb-2 ml-6">{pendingApproval.message}</p>
          <div className="flex gap-2 ml-6">
            <button
              onClick={() => props.onApprove({ action: 'allow_once' })}
              className="flex items-center gap-1 px-3 py-1 rounded-md bg-primary text-primary-foreground text-xs cursor-pointer hover:opacity-90 transition-opacity"
            >
              <Check className="h-3 w-3" /> 允许
            </button>
            <button
              onClick={() => props.onApprove({ action: 'deny' })}
              className="flex items-center gap-1 px-3 py-1 rounded-md bg-destructive/10 text-destructive text-xs cursor-pointer hover:bg-destructive/20 transition-colors"
            >
              <X className="h-3 w-3" /> 拒绝
            </button>
          </div>
        </div>
      )}

      {pendingQuestions.length > 0 && (
        <QuestionPanel
          // 换了一组问题就整个重来：上一组勾的、填的不带过来
          key={pendingQuestions.map((question) => question.id).join(',')}
          questions={pendingQuestions}
          onAnswer={props.onAnswerQuestions}
        />
      )}

      {/* 装配自检：跑不起来或第一次用到那一块才会碰壁的原因，挂在输入区上方 */}
      {readiness.length > 0 && (
        <div
          role="status"
          className="shrink-0 border-t border-border px-6 py-2 text-xs space-y-1 bg-amber-500/10"
        >
          <div className="flex items-center gap-1 text-amber-600 dark:text-amber-400">
            <span aria-hidden>⚠</span>
            <span>装配自检有发现</span>
          </div>
          {readiness.map((finding, index) => (
            <p
              key={index}
              className={finding.level === 'error' ? 'text-destructive' : 'text-amber-600 dark:text-amber-400'}
            >
              {readinessLine(finding)}
            </p>
          ))}
        </div>
      )}

      {/* 输入区 */}
      <div className="shrink-0 space-y-1 px-6 pt-2 pb-4 mx-auto w-full max-w-[680px]">
        {/* @ 引用浮层（贴输入框上方） */}
        {mentionQuery !== null && mentionItems.length > 0 && (
          <div className="rounded-md border border-border bg-background shadow-md overflow-hidden">
            {mentionItems.map((item, i) => (
              <button
                key={`${item.kind}-${item.label}`}
                onMouseDown={(e) => {
                  e.preventDefault()
                  const caret = textareaRef.current?.selectionStart ?? input.length
                  const start = detectMention(input, caret)
                    ?? Math.max(0, caret - mentionQuery.length - 1)
                  pickMention(item.insert, start)
                }}
                onMouseEnter={() => setMentionSelected(i)}
                className={`w-full flex items-center gap-2 text-left text-xs px-3 py-2 cursor-pointer ${
                  i === mentionSelected ? 'bg-accent text-accent-foreground' : 'hover:bg-accent/40'
                }`}
              >
                {item.kind === 'doc'
                  ? <FileText className="h-3 w-3 shrink-0 text-muted-foreground" />
                  : <AtSign className="h-3 w-3 shrink-0 text-muted-foreground" />}
                <span className="truncate">{item.label}</span>
                <span className="ml-auto text-xs text-muted-foreground shrink-0">
                  {item.kind === 'doc' ? '文档' : '文件'}
                </span>
              </button>
            ))}
          </div>
        )}

        {/* 命令浮层 */}
        {cmdCandidates.length > 0 && (
          <div className="rounded-md border border-border bg-background shadow-md overflow-hidden">
            {cmdCandidates.map((c, i) => (
              <button
                key={c.name}
                onMouseDown={(e) => { e.preventDefault(); runCommand(c.name) }}
                onMouseEnter={() => setCmdSelected(i)}
                className={`w-full flex items-center gap-3 text-left text-xs px-3 py-2 cursor-pointer ${
                  i === cmdSelected ? 'bg-accent text-accent-foreground' : 'hover:bg-accent/40'
                }`}
              >
                <span className="w-24 shrink-0 font-mono">{c.name}</span>
                <span className="text-muted-foreground truncate">{c.desc}</span>
              </button>
            ))}
          </div>
        )}

        {/* 一体输入卡：textarea + 底栏（ZCode 式：+ 引用 / 完全访问 · 模型 / 思考 / 用量 / ↑ 发送） */}
        <div className="rounded-lg border border-border bg-muted/20 focus-within:border-primary/40 focus-within:bg-background transition-colors px-3 pt-3 pb-2">
          <div className="flex items-end gap-2">
            <textarea
              ref={textareaRef}
              value={input}
              onChange={onTextareaChange}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault()
                  void handleSend()
                  return
                }
                onTextareaKey(e)
              }}
              placeholder={props.placeholder}
              rows={1}
              className="flex-1 bg-transparent text-sm outline-none resize-none placeholder:text-muted-foreground/60 max-h-40"
            />
          </div>

          {/* 底栏：左 = 引用与权限态；右 = 用量 + 模型/思考 + 发送 */}
          <div className="flex items-center gap-2 pt-2 mt-2 border-t border-border/60">
            {isElectron() && (
              <button
                onClick={() => void pickFileToMention()}
                title="引用文件或目录"
                className="shrink-0 w-7 h-7 flex items-center justify-center rounded-lg text-muted-foreground hover:bg-accent hover:text-foreground transition-colors cursor-pointer"
              >
                <Plus className="h-4 w-4" />
              </button>
            )}
            <span
              className="flex items-center gap-1 text-xs text-amber-500/90 bg-amber-500/10 rounded-md px-2 py-1 shrink-0"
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
                  render={
                    <button
                      className="flex max-w-[160px] items-center gap-1 bg-muted/40 rounded-md px-2 py-1 text-xs outline-none cursor-pointer hover:bg-muted/60 transition-colors shrink-0"
                      title="切换模型"
                    />
                  }
                >
                  <Cpu className="h-3 w-3 shrink-0 text-muted-foreground" />
                  <span className="truncate">{currentModelEntry || model || '未配置模型'}</span>
                </PopoverTrigger>
                <PopoverContent align="end" className="max-h-48 w-56 overflow-y-auto p-1">
                  {models.length === 0 ? (
                    <p className="px-2 py-2 text-xs text-muted-foreground">没有可用模型</p>
                  ) : (
                    models.map((candidate) => (
                      <button
                        key={candidate}
                        onClick={() => {
                          setModelOpen(false)
                          props.onSetModel(candidate)
                        }}
                        className={`w-full rounded px-2 py-2 text-left text-xs cursor-pointer hover:bg-accent/40 ${
                          modelMatches(candidate, model) ? 'font-medium text-primary' : 'text-foreground'
                        }`}
                      >
                        {candidate}
                      </button>
                    ))
                  )}
                </PopoverContent>
              </Popover>

              <Popover open={thinkingOpen} onOpenChange={setThinkingOpen}>
                <PopoverTrigger
                  render={
                    <button
                      className="flex items-center gap-1 text-xs bg-muted/40 rounded-md px-2 py-1 outline-none cursor-pointer hover:bg-muted/60 transition-colors shrink-0"
                      title="思考强度"
                    />
                  }
                >
                  <Brain className="h-3 w-3 text-muted-foreground" />
                  {THINKING_OPTIONS.find((o) => o.value === thinking)?.label ?? '默认'}
                </PopoverTrigger>
                <PopoverContent align="end" className="w-32 p-1">
                  {THINKING_OPTIONS.map((o) => (
                    <button
                      key={o.value}
                      onClick={() => { setThinkingOpen(false); props.onSetThinking(o.value) }}
                      className={`w-full text-left text-xs px-2 py-2 rounded cursor-pointer hover:bg-accent/40 flex items-center justify-between ${o.value === thinking ? 'text-primary font-medium' : 'text-foreground'}`}
                    >
                      {o.label}
                      {o.value === thinking && <Check className="h-3 w-3" />}
                    </button>
                  ))}
                </PopoverContent>
              </Popover>

              {/* 圆形发送/停止（ZCode 式 ↑） */}
              {streaming ? (
                <button
                  onClick={props.onAbort}
                  title="停止"
                  className="shrink-0 w-8 h-8 rounded-full bg-destructive/15 text-destructive flex items-center justify-center cursor-pointer hover:bg-destructive/25 transition-colors"
                >
                  <Square className="h-3 w-3 fill-current" />
                </button>
              ) : (
                <button
                  onClick={() => void handleSend()}
                  disabled={!input.trim()}
                  title="发送"
                  className="shrink-0 w-8 h-8 rounded-full bg-primary text-primary-foreground disabled:opacity-25 flex items-center justify-center cursor-pointer hover:opacity-90 transition-all"
                >
                  <ArrowUp className="h-4 w-4" />
                </button>
              )}
            </div>
          </div>
        </div>

        {/* 快捷键提示行 */}
        <div className="flex items-center gap-2 px-1 text-xs text-muted-foreground/70">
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

// ─── 上下文用量（每次模型调用后 Usage 事件刷新） ─────────────────

function ContextMeter({ used, max }: { used: number; max: number }) {
  const pct = Math.min(100, Math.round((used / max) * 100))
  const fmt = (n: number) => n.toLocaleString()
  // 阈值对齐自动压缩策略的节奏：临近压缩变黄，超过即红
  const barColor = pct >= 90 ? 'bg-red-500' : pct >= 70 ? 'bg-amber-500' : 'bg-emerald-500'
  return (
    <div
      className="ml-auto flex items-center gap-2"
      title={`上下文 ${fmt(used)} / ${fmt(max)} tokens（自动压缩阈值内）`}
    >
      <Gauge className="h-3 w-3 text-muted-foreground" />
      <span className="text-xs text-muted-foreground tabular-nums">{pct}%</span>
      <div className="w-12 h-1 rounded-full bg-muted overflow-hidden">
        <div className={`h-full rounded-full transition-all ${barColor}`} style={{ width: `${pct}%` }} />
      </div>
    </div>
  )
}

// ─── 消息渲染（缩进块用户消息 / 全宽 assistant / 折叠 thinking） ──

function QuestionPanel({
  questions,
  onAnswer,
}: {
  questions: UserQuestionView[]
  onAnswer(answers: QuestionAnswerView[] | null): void
}) {
  const [selected, setSelected] = useState<Record<string, number[]>>({})
  const [custom, setCustom] = useState<Record<string, string>>({})

  const choose = (question: UserQuestionView, index: number) => {
    setSelected((current) => ({
      ...current,
      [question.id]: question.multi_select
        ? current[question.id]?.includes(index)
          ? current[question.id].filter((item) => item !== index)
          : [...(current[question.id] ?? []), index].sort((a, b) => a - b)
        : [index],
    }))
  }

  const complete = questions.every((question) => {
    const picked = selected[question.id]?.length ?? 0
    return picked > 0 || (custom[question.id]?.trim().length ?? 0) > 0
  })

  const submit = () => {
    onAnswer(
      questions.map((question) => ({
        id: question.id,
        selected: selected[question.id] ?? [],
        custom: custom[question.id]?.trim() || null,
      })),
    )
  }

  return (
    <div className="shrink-0 border-t border-border p-3 bg-muted/30 space-y-3">
      {questions.map((question) => (
        <div key={question.id} className="space-y-2">
          <div className="flex items-center gap-2">
            <Brain className="h-4 w-4 text-primary shrink-0" />
            <span className="text-sm font-medium">{question.header}</span>
            <span className="text-xs text-muted-foreground">{question.question}</span>
          </div>
          {question.detail && (
            <p className="text-xs text-muted-foreground ml-6">{question.detail}</p>
          )}
          <div className="ml-6 flex flex-col gap-2">
            {question.options.map((option, index) => {
              const active = selected[question.id]?.includes(index) ?? false
              return (
                <button
                  key={`${question.id}-${index}`}
                  onClick={() => choose(question, index)}
                  className={`text-left px-3 py-2 rounded-md border text-xs transition-colors cursor-pointer ${
                    active
                      ? 'border-primary/60 bg-primary/10 text-foreground'
                      : 'border-border bg-background text-muted-foreground hover:bg-accent/40'
                  }`}
                >
                  <span className="font-medium">{option.label}</span>
                  {option.description && (
                    <span className="block text-xs text-muted-foreground">{option.description}</span>
                  )}
                </button>
              )
            })}
            <input
              value={custom[question.id] ?? ''}
              onChange={(event) =>
                setCustom((current) => ({ ...current, [question.id]: event.target.value }))
              }
              placeholder="其它答案（可选）"
              className="px-3 py-2 rounded-md border border-border bg-background text-xs outline-none focus:border-primary/60"
            />
          </div>
        </div>
      ))}
      <div className="flex justify-end gap-2">
        <button
          onClick={() => onAnswer(null)}
          className="px-3 py-1 rounded-md text-xs text-muted-foreground hover:bg-accent cursor-pointer"
        >
          跳过
        </button>
        <button
          disabled={!complete}
          onClick={submit}
          className="flex items-center gap-1 px-3 py-1 rounded-md bg-primary text-primary-foreground text-xs cursor-pointer hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
        >
          <Check className="h-3 w-3" /> 提交
        </button>
      </div>
    </div>
  )
}

/**
 * 一条消息。memo：流式时只有末尾那条的 entry 身份会变（chat-kit 的归约只替换
 * 最后一条，其余条目原样返回），历史消息的 ReactMarkdown 不必重解析。
 * active 只给「流式中的最后一条 assistant」，光标不会跑到历史消息上。
 */
const EntryView = memo(function EntryViewImpl({
  entry, active, onToggle,
}: {
  entry: Entry
  active: boolean
  onToggle: (id: string) => void
}) {
  switch (entry.kind) {
    case 'user': {
      const text = blocksText(entry.blocks)
      // ZCode 桌面式：右对齐圆角气泡，hover 出复制
      return (
        <div className="group chat-user flex items-start justify-end gap-2">
          <div className="max-w-[78%] rounded-lg rounded-br-md border border-primary/15 bg-primary/10 px-4 py-2 space-y-1">
            {entry.blocks.map((block, index) => (
              <BlockView key={index} block={block} mode="plain" />
            ))}
          </div>
          {text && <CopyButton text={text} />}
        </div>
      )
    }
    case 'assistant': {
      const thinking = thinkingText(entry.blocks)
      const text = blocksText(entry.blocks)
      return (
        <div className="group flex gap-3">
          <div className="flex-1 min-w-0 pt-1">
            {thinking && (
              <button
                onClick={() => onToggle(entry.id)}
                className="flex items-center gap-2 text-xs text-muted-foreground/80 hover:text-foreground cursor-pointer mb-1"
              >
                {entry.thinkingOpen ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
                {active ? (
                  <Loader2 className="h-3 w-3 animate-spin" />
                ) : (
                  <Brain className="h-3 w-3" />
                )}
                <span>{active ? '思考中…' : '思考'}</span>
              </button>
            )}
            {entry.thinkingOpen && thinking && (
              <ThinkingBody text={thinking} active={active} />
            )}
            <div className="text-sm text-foreground leading-relaxed space-y-1">
              {/* 思考已抽到上面统一折叠，这里按块顺序排剩下的内容 */}
              {entry.blocks.map((block, index) =>
                block.kind === 'thinking' ? null : (
                  // 流式中的那条还走 ReactMarkdown；落定的换成块树渲染
                  <BlockView key={index} block={block} mode={active ? 'markdown' : 'blocks'} />
                ),
              )}
              {active && text && (
                <span className="inline-block w-2 h-4 -mb-1 bg-primary animate-pulse rounded-sm" />
              )}
            </div>
          </div>
          {text && <CopyButton text={text} />}
        </div>
      )
    }
    case 'tool': {
      // 名字 → 卡片：表在 toolCards.tsx，没注册的工具名吃默认卡
      const ToolCard = toolCardFor(entry.name)
      // 表里存的是模块级组件，引用恒定，remount 不会发生；规则看不见表的内容
      // eslint-disable-next-line react-hooks/static-components
      return <ToolCard tool={entry} onToggle={onToggle} />
    }
    case 'notice':
      return (
        <div className="ml-6 text-xs text-muted-foreground whitespace-pre-wrap bg-muted/30 rounded-md p-2 border border-border/50">
          {entry.text}
        </div>
      )
    case 'error':
      return (
        <div className="ml-6 rounded-md px-3 py-2 text-xs bg-destructive/10 text-destructive border border-destructive/20">
          {entry.message}
        </div>
      )
  }
})

/** hover 复制按钮（消息右缘） */
function CopyButton({ text }: { text: string }) {
  const [copied, setCopied] = useState(false)
  const onCopy = useCallback(async () => {
    await navigator.clipboard.writeText(text).catch(() => {})
    setCopied(true)
    setTimeout(() => setCopied(false), 1200)
  }, [text])
  return (
    <button
      onClick={onCopy}
      title="复制"
      className="self-start mt-1 opacity-0 group-hover:opacity-100 shrink-0 w-6 h-6 flex items-center justify-center rounded text-muted-foreground hover:text-foreground transition-all cursor-pointer"
    >
      {copied ? <Check className="h-3 w-3 text-green-500" /> : <Copy className="h-3 w-3" />}
    </button>
  )
}


/** 展开的思考正文：左侧一道淡竖线，行高比正文松一档；流式思考时跟着滚到底 */
const ThinkingBody = memo(function ThinkingBody({ text, active }: { text: string; active: boolean }) {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = ref.current
    if (active && el) el.scrollTop = el.scrollHeight
  }, [text, active])
  return (
    <div
      ref={ref}
      className="text-xs leading-6 text-muted-foreground border-l-2 border-border pl-3 mb-2 whitespace-pre-wrap max-h-72 overflow-y-auto"
    >
      {text}
    </div>
  )
})
