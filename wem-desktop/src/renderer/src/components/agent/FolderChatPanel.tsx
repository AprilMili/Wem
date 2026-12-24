/**
 * FolderChatPanel — 对话面板（会话标签的内容）
 *
 * 一个标签一块分片（agentStore.chats[tabKey]）：挂上时 attach（订这条会话），卸下时 detach（退订），
 * 切标签不动别的分片。列表、新建在侧边栏；切换会话就是切标签。渲染委托 ChatView。
 * 会话归哪个文件夹由点「新建对话」的那个列表决定（lib/newChat），这里不认工作台的文件夹。
 */
import { useCallback, useEffect, useMemo, useRef } from 'react'
import { Sparkles, FolderOpen } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { useModelStore } from '@/stores/modelStore'
import { useFolderStore } from '@/stores/folderStore'
import { newChatInCurrentFolder } from '@/lib/newChat'
import { fileBaseName } from '@/lib/paths'
import { isElectron } from '@/api/fs'
import { Button } from '@/components/ui/button'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { ChatView } from './ChatView'
import { COMMON_COMMANDS, type ChatCommand } from './slashCommands'
import { TaskCard } from './TaskCard'
import { emptyContext, type Entry, type ThinkingLevel } from '@/stores/chat'
import type { ApprovalDecision } from '@/api/agent'
import type { QuestionAnswerView } from '@/api/generated/QuestionAnswerView'
import type { RosterEntryView } from '@/api/generated/RosterEntryView'
import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'
import type { ReactNode } from 'react'

const FOLDER_COMMANDS: ChatCommand[] = [
  { name: '/new', desc: '新建会话' },
  ...COMMON_COMMANDS,
]

/** 分片还没建好（刚挂上那一瞬）时用的空上下文：稳定引用，不让 ChatView 每次渲染换身份 */
const NO_CTX = emptyContext()
const NO_READINESS: ReadinessFindingView[] = []

export function FolderChatPanel({ tabKey, sessionId }: { tabKey: string; sessionId: string | null }) {
  // 只订阅渲染要用的切片：整个 store 订阅会让每个 token 都重渲染整个面板
  const shard = useAgentStore((s) => s.chats[tabKey])
  const ctx = shard?.ctx ?? NO_CTX
  const model = shard?.model ?? ''
  const thinking = shard?.thinking ?? 'default'
  const tasks = shard?.tasks ?? EMPTY_TASKS
  const draft = shard?.draft ?? ''
  const selectedAgent = shard?.selectedAgent ?? 'main'
  const readiness =
    shard?.agents.find((agent) => agent.id === selectedAgent)?.readiness ?? NO_READINESS

  const models = useModelStore((s) => s.models)
  const dir = useFolderStore((s) => s.dir)
  const personalDir = useFolderStore((s) => s.personalDir)
  // store 的方法引用恒定：取一次快照当回调，ChatView 的 props 不再每次渲染换身份
  const actions = useMemo(() => useAgentStore.getState(), [])

  // 只在标签挂上/卸下时 attach/detach：会话 id 之后由 send() 绑上，prop 变化不代表要重订阅
  const sessionIdRef = useRef(sessionId)
  sessionIdRef.current = sessionId
  useEffect(() => {
    const store = useAgentStore.getState()
    void store.init()
    void store.attach(tabKey, sessionIdRef.current)
    return () => useAgentStore.getState().detach(tabKey)
  }, [tabKey])

  const onSend = useCallback((text: string) => void actions.send(tabKey, text), [actions, tabKey])
  const onAbort = useCallback(() => void actions.abort(tabKey), [actions, tabKey])
  const onApprove = useCallback(
    (decision: ApprovalDecision) => void actions.approve(tabKey, decision),
    [actions, tabKey],
  )
  const onAnswerQuestions = useCallback(
    (answers: QuestionAnswerView[] | null) => void actions.answerQuestions(tabKey, answers),
    [actions, tabKey],
  )
  const onToggleEntry = useCallback((id: string) => actions.toggleEntry(tabKey, id), [actions, tabKey])
  const onSetModel = useCallback((next: string) => void actions.setModel(tabKey, next), [actions, tabKey])
  const onDraftChange = useCallback((text: string) => actions.setDraft(tabKey, text), [actions, tabKey])
  const onSetThinking = useCallback(
    (level: ThinkingLevel) => void actions.setThinking(tabKey, level),
    [actions, tabKey],
  )
  const onCommand = useCallback(
    (name: string) => {
      if (name === '/new') newChatInCurrentFolder()
      else actions.runCommand(tabKey, name)
    },
    [actions, tabKey],
  )

  /**
   * 任务卡挂在「发起它的那条工具消息」后面：工具结果的 task_id（协议 ToolResult.task_id）与任务行 id 对上的
   * 就锚在它后面；对不上的（比如实时流里工具结果还没带 task_id 的那一段）挂到最后一条消息后面，宁可位置不准也不丢。
   */
  const mine = useMemo(
    () => tasks.filter((task) => (task.agent_id ?? 'main') === selectedAgent),
    [tasks, selectedAgent],
  )
  const entryExtra = useMemo(() => {
    if (mine.length === 0) return undefined
    const anchored = new Map<string, RosterEntryView[]>()
    const leftovers: RosterEntryView[] = []
    for (const task of mine) {
      const hit = ctx.entries.find((entry) => entry.kind === 'tool' && entry.taskId === task.id)
      if (hit === undefined) {
        leftovers.push(task)
        continue
      }
      anchored.set(hit.id, [...(anchored.get(hit.id) ?? []), task])
    }
    const lastId = ctx.entries[ctx.entries.length - 1]?.id
    return (entry: Entry): ReactNode => {
      const cards = [...(anchored.get(entry.id) ?? []), ...(entry.id === lastId ? leftovers : [])]
      if (cards.length === 0) return null
      return cards.map((task) => <TaskCard key={task.id} task={task} sessionId={ctx.sessionId} />)
    }
  }, [ctx.entries, ctx.sessionId, mine])

  // 个人空间没设路径、工作台也没选文件夹：对话没有可归的地方，引导先选一个（助手标签不依赖文件夹）
  if (!dir && personalDir === '') {
    return (
      <div className="flex-1 flex flex-col items-center justify-center text-center gap-3 bg-background">
        <div className="w-12 h-12 rounded-lg bg-primary/10 flex items-center justify-center">
          <Sparkles className="h-6 w-6 text-subtle-foreground" />
        </div>
        <div>
          <p className="text-sm font-medium text-foreground">对话要归一个文件夹</p>
          <p className="text-xs text-muted-foreground mt-1">
            随时可用的<span className="text-foreground">助手</span>不依赖文件夹（✦）
          </p>
        </div>
        {isElectron() && (
          <Button variant="outline" size="sm" onClick={() => void pickFolderToOpen()}>
            <FolderOpen /> 打开文件夹…
          </Button>
        )}
      </div>
    )
  }

  return (
    <ChatView
      ctx={ctx}
      variant="folder"
      header={<SessionTitle tabKey={tabKey} />}
      models={models}
      model={model}
      thinking={thinking}
      readiness={readiness}
      commands={FOLDER_COMMANDS}
      draft={draft}
      onDraftChange={onDraftChange}
      placeholder="发送消息…（/ 命令 · @ 引用）"
      emptyTitle="开始对话"
      onSend={onSend}
      onAbort={onAbort}
      onApprove={onApprove}
      onAnswerQuestions={onAnswerQuestions}
      onToggleEntry={onToggleEntry}
      onCommand={onCommand}
      onSetModel={onSetModel}
      onSetThinking={onSetThinking}
      entryExtra={entryExtra}
    />
  )
}

const EMPTY_TASKS: RosterEntryView[] = []

/** 会话页头部：只有当前对话的标题。切换、新建都在侧边栏的对话列表，这里不再放一份 */
function SessionTitle({ tabKey }: { tabKey: string }) {
  const sessionId = useAgentStore((s) => s.chats[tabKey]?.ctx.sessionId ?? null)
  const session = useAgentStore((s) => s.sessions.find((candidate) => candidate.id === sessionId))
  const pendingFolder = useAgentStore((s) => s.chats[tabKey]?.pendingFolder ?? null)
  // 还没有标题（刚点的新建）时显示归属的文件夹：已建会话看它的，空白对话看点名要归的那个
  const folderName = session?.folder ?? pendingFolder
  return (
    <div className="flex min-w-0 flex-1 items-center px-2 py-1 text-sm">
      <span className="truncate">{session?.title || (folderName ? `对话 · ${fileBaseName(folderName)}` : '对话')}</span>
    </div>
  )
}
