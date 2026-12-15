/**
 * FolderChatPanel — 文件夹对话面板（会话标签的内容）
 *
 * 绑定当前文件夹的多会话流程（agentStore）。列表、切换、新建都在侧边栏的对话列表里，
 * 这里只有标题、消息流与输入框。渲染委托 ChatView。
 */
import { useCallback, useEffect, useMemo } from 'react'
import { Sparkles, FolderOpen } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { useModelStore } from '@/stores/modelStore'
import { useFolderStore } from '@/stores/folderStore'
import { isElectron } from '@/api/fs'
import { Button } from '@/components/ui/button'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { ChatView, type ChatCommand } from './ChatView'
import { TaskCard } from './TaskCard'
import { blocksText, type Entry } from '@/stores/chat-kit'
import type { RosterEntry } from '@/api/generated/RosterEntry'
import type { ReactNode } from 'react'

const FOLDER_COMMANDS: ChatCommand[] = [
  { name: '/new', desc: '新建会话' },
  { name: '/model', desc: '切换模型 / 思考' },
  { name: '/compact', desc: '压缩上下文' },
  { name: '/permissions', desc: '查看权限规则' },
  { name: '/clear', desc: '清空当前对话' },
]

export function FolderChatPanel() {
  // 只订阅渲染要用的切片：整个 store 订阅会让每个 token 都重渲染整个面板
  const ctx = useAgentStore((s) => s.ctx)
  const model = useAgentStore((s) => s.model)
  const thinking = useAgentStore((s) => s.thinking)
  const tasks = useAgentStore((s) => s.tasks)
  const selectedAgent = useAgentStore((s) => s.selectedAgent)

  const models = useModelStore((s) => s.models)
  const dir = useFolderStore((s) => s.dir)
  // store 的方法引用恒定：取一次快照当回调，ChatView 的 props 不再每次渲染换身份
  const actions = useMemo(() => useAgentStore.getState(), [])

  useEffect(() => {
    void useAgentStore.getState().init()
  }, [])

  const onCommand = useCallback((name: string) => {
    if (name === '/new') void actions.newSession()
    else if (name === '/compact') void actions.compact()
    else if (name === '/permissions') void actions.showPermissions()
    else if (name === '/clear') actions.clearEntries()
  }, [actions])

  /**
   * 任务卡挂在「发起它的那条工具消息」后面：协议没给结构化的 task_id 字段，只能看
   * 结果正文里有没有这个任务 id；对不上的挂到最后一条消息后面，宁可位置不准也不丢。
   */
  const mine = useMemo(
    () => tasks.filter((task) => (task.agent_id ?? 'main') === selectedAgent),
    [tasks, selectedAgent],
  )
  const entryExtra = useMemo(() => {
    if (mine.length === 0) return undefined
    const anchored = new Map<string, RosterEntry[]>()
    const leftovers: RosterEntry[] = []
    for (const task of mine) {
      const hit = ctx.entries.find(
        (entry) => entry.kind === 'tool' && blocksText(entry.result).includes(task.id),
      )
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
      return cards.map((task) => <TaskCard key={task.id} task={task} />)
    }
  }, [ctx.entries, mine])

  // 没打开文件夹：引导（助手标签不依赖文件夹——这正是两个入口的意义）
  if (!dir) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center text-center gap-3 bg-background">
        <div className="w-12 h-12 rounded-lg bg-primary/10 flex items-center justify-center">
          <Sparkles className="h-6 w-6 text-primary/40" />
        </div>
        <div>
          <p className="text-sm font-medium text-foreground">文件夹对话需要一个文件夹</p>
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
      header={<SessionTitle />}
      models={models}
      model={model}
      thinking={thinking}
      commands={FOLDER_COMMANDS}
      placeholder="发送消息…（/ 命令 · @ 引用）"
      emptyTitle="开始对话"
      onSend={actions.send}
      onAbort={actions.abort}
      onApprove={actions.approve}
      onAnswerQuestions={actions.answerQuestions}
      onToggleEntry={actions.toggleEntry}
      onCommand={onCommand}
      onSetModel={actions.setModel}
      onSetThinking={actions.setThinking}
      entryExtra={entryExtra}
    />
  )
}

/** 会话页头部：只有当前对话的标题。切换、新建都在侧边栏的对话列表，这里不再放一份 */
function SessionTitle() {
  const sessionId = useAgentStore((s) => s.ctx.sessionId)
  const title = useAgentStore((s) => s.sessions.find((candidate) => candidate.id === sessionId)?.title ?? null)
  const folderName = useFolderStore((s) =>
    s.dir === null ? null : (s.dir.split(/[\\/]/).filter(Boolean).pop() ?? s.dir),
  )
  return (
    <div className="flex min-w-0 flex-1 items-center px-2 py-1 text-sm">
      <span className="truncate">{title || (folderName ? `对话 · ${folderName}` : '对话')}</span>
    </div>
  )
}
