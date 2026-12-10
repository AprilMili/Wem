/**
 * AssistantPanel — 全局助手面板（✦ tab 容器）
 *
 * 单会话流程（assistantStore）：无切换、无新建、无删除——打开即恢复
 * 那一条长会话。渲染全部委托 ChatView；这里只做 store 接线与头部标识。
 */
import { useCallback, useEffect, useMemo } from 'react'
import { Sparkles } from 'lucide-react'
import { useAssistantStore } from '@/stores/assistantStore'
import { useModelStore } from '@/stores/modelStore'
import { ChatView, type ChatCommand } from './ChatView'

/** 助手无 /new（单会话，不新建） */
const ASSISTANT_COMMANDS: ChatCommand[] = [
  { name: '/model', desc: '切换模型 / 思考' },
  { name: '/compact', desc: '压缩上下文' },
  { name: '/permissions', desc: '查看权限规则' },
  { name: '/clear', desc: '清空当前对话' },
]

export function AssistantPanel() {
  // 只订阅渲染要用的切片：整个 store 订阅会让每个 token 都重渲染整个面板
  const ctx = useAssistantStore((s) => s.ctx)
  const model = useAssistantStore((s) => s.model)
  const thinking = useAssistantStore((s) => s.thinking)
  const models = useModelStore((s) => s.models)

  useEffect(() => {
    void useAssistantStore.getState().init()
  }, [])

  // store 的方法引用恒定：取一次快照当回调，ChatView 的 props 不再每次渲染换身份，
  // EntryView 的 memo 才不会被 onToggle 的新闭包冲掉
  const actions = useMemo(() => useAssistantStore.getState(), [])

  const onCommand = useCallback((name: string) => {
    if (name === '/compact') void actions.compact()
    else if (name === '/permissions') void actions.showPermissions()
    else if (name === '/clear') actions.clearEntries()
  }, [actions])

  return (
    <ChatView
      ctx={ctx}
      variant="assistant"
      models={models}
      model={model}
      thinking={thinking}
      commands={ASSISTANT_COMMANDS}
      placeholder="和助手聊聊…（/ 命令 · @ 引用）"
      emptyTitle="和助手聊点什么"
      emptyHint="跨文件夹的事都可以找它：整理知识库、写东西、问问题、协作编辑任意文件"
      header={
        <div className="flex-1 flex items-center gap-1.5 text-sm px-2 py-1 min-w-0">
          <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary" />
          <span className="truncate">助手</span>
        </div>
      }
      onSend={actions.send}
      onAbort={actions.abort}
      onApprove={actions.approve}
      onAnswerQuestions={actions.answerQuestions}
      onToggleEntry={actions.toggleEntry}
      onCommand={onCommand}
      onSetModel={actions.setModel}
      onSetThinking={actions.setThinking}
    />
  )
}
