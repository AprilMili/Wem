/**
 * 标签的图标与状态：TabButton 与 TabOverflowMenu 共用同一份，两处画出的图标、状态点与文字一致。
 *
 * 未保存看代码标签的编辑会话（isDirty）；运行中看会话分片的 streaming（与聊天面板同一份状态，
 * 两个 store 的订阅都只回布尔，别的会话变化不重画这个标签）。
 */
import { FileCode, FileText, MessageSquare, Sparkles, SquareTerminal } from 'lucide-react'
import type { LayoutTab, TabKind } from '@/layout/windowModel'
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { useAgentStore } from '@/stores/agentStore'
import { useAssistantStore } from '@/stores/assistantStore'

/** 标签种类 → 图标：16px，线宽随字重 */
export const TAB_ICONS: Record<TabKind, typeof FileText> = {
  chat: MessageSquare,
  assistant: Sparkles,
  note: FileText,
  code: FileCode,
  terminal: SquareTerminal,
}

export function useTabState(tab: LayoutTab): { dirty: boolean; running: boolean } {
  const session = useFileEditorStore((s) => (tab.filePath === undefined ? undefined : s.sessions[tab.filePath]))
  const dirty = tab.kind === 'code' && isDirty(session)
  const chatRunning = useAgentStore((s) => tab.kind === 'chat' && (s.chats[tab.id]?.ctx.streaming ?? false))
  const assistantRunning = useAssistantStore((s) => tab.kind === 'assistant' && (s.chats[tab.id]?.ctx.streaming ?? false))
  return { dirty, running: chatRunning || assistantRunning }
}