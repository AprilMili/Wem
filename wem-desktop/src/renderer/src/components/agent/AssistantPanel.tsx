/**
 * AssistantPanel — 全局助手面板（✦ 标签容器）
 *
 * 分片与文件夹对话同一套形状：助手只有一块（键是助手标签的 id）。挂上时 attach（没会话就恢复
 * 最近一条全局会话，有就订阅），卸下时 detach。无切换、无新建、无删除——那一条长会话。
 * 渲染全部委托 ChatView；这里只做 store 接线与头部标识。
 */
import { useCallback, useEffect, useMemo } from 'react'
import { Sparkles } from 'lucide-react'
import { useAssistantStore } from '@/stores/assistantStore'
import { useModelStore } from '@/stores/modelStore'
import { ASSISTANT_TAB_ID } from '@/layout/windowModel'
import { ChatView, type ChatCommand } from './ChatView'
import { emptyContext, type ThinkingLevel } from '@/stores/chat-kit'
import type { ApprovalDecision, QuestionAnswerView } from '@/api/types'
import type { ReadinessFindingView } from '@/api/generated/ReadinessFindingView'

/** 助手无 /new（单会话，不新建） */
const ASSISTANT_COMMANDS: ChatCommand[] = [
  { name: '/model', desc: '切换模型 / 思考' },
  { name: '/compact', desc: '压缩上下文' },
  { name: '/permissions', desc: '查看权限规则' },
  { name: '/clear', desc: '清空当前对话' },
]

/** 分片还没建好（刚挂上那一瞬）时用的空上下文：稳定引用 */
const NO_CTX = emptyContext()
const NO_READINESS: ReadinessFindingView[] = []
const KEY = ASSISTANT_TAB_ID

export function AssistantPanel() {
  // 只订阅渲染要用的切片：整个 store 订阅会让每个 token 都重渲染整个面板
  const shard = useAssistantStore((s) => s.chats[KEY])
  const ctx = shard?.ctx ?? NO_CTX
  const model = shard?.model ?? ''
  const thinking = shard?.thinking ?? 'default'
  const readiness = shard?.agents.find((agent) => agent.id === 'main')?.readiness ?? NO_READINESS
  const models = useModelStore((s) => s.models)

  useEffect(() => {
    void useAssistantStore.getState().init()
    void useAssistantStore.getState().attach(KEY)
    return () => useAssistantStore.getState().detach(KEY)
  }, [])

  // store 的方法引用恒定：取一次快照当回调，ChatView 的 props 不再每次渲染换身份，
  // EntryView 的 memo 才不会被 onToggle 的新闭包冲掉
  const actions = useMemo(() => useAssistantStore.getState(), [])

  const onSend = useCallback((text: string) => void actions.send(KEY, text), [actions])
  const onAbort = useCallback(() => void actions.abort(KEY), [actions])
  const onApprove = useCallback(
    (decision: ApprovalDecision) => void actions.approve(KEY, decision),
    [actions],
  )
  const onAnswerQuestions = useCallback(
    (answers: QuestionAnswerView[] | null) => void actions.answerQuestions(KEY, answers),
    [actions],
  )
  const onToggleEntry = useCallback((id: string) => actions.toggleEntry(KEY, id), [actions])
  const onSetModel = useCallback((next: string) => void actions.setModel(KEY, next), [actions])
  const onSetThinking = useCallback((level: ThinkingLevel) => void actions.setThinking(KEY, level), [actions])
  const onCommand = useCallback(
    (name: string) => {
      if (name === '/compact') void actions.compact(KEY)
      else if (name === '/permissions') void actions.showPermissions(KEY)
      else if (name === '/clear') actions.clearEntries(KEY)
    },
    [actions],
  )

  return (
    <ChatView
      ctx={ctx}
      variant="assistant"
      models={models}
      model={model}
      thinking={thinking}
      readiness={readiness}
      commands={ASSISTANT_COMMANDS}
      placeholder="和助手聊聊…（/ 命令 · @ 引用）"
      emptyTitle="和助手聊点什么"

      header={
        <div className="flex-1 flex items-center gap-2 text-sm px-2 py-1 min-w-0">
          <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary" />
          <span className="truncate">助手</span>
        </div>
      }
      onSend={onSend}
      onAbort={onAbort}
      onApprove={onApprove}
      onAnswerQuestions={onAnswerQuestions}
      onToggleEntry={onToggleEntry}
      onCommand={onCommand}
      onSetModel={onSetModel}
      onSetThinking={onSetThinking}
    />
  )
}
