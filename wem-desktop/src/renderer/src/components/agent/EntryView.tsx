/**
 * EntryView — 对话流里一条消息的渲染
 *
 * 用户消息（缩进气泡 + 复制）/ 助手（思考折叠 + 正文 + 复制）/ 工具（按名字查 toolCards 的表）/
 * 提示行 / 错误行。memo：流式时只有末尾那条的 entry 身份会变（stores/chat 的归约只替换
 * 最后一条，其余条目原样返回），历史消息不必重渲染。
 * active 只给「流式中的最后一条 assistant」，光标不会跑到历史消息上。
 */

import { memo, useCallback, useEffect, useRef, useState } from 'react'
import { Brain, Check, ChevronDown, ChevronRight, Copy, Loader2 } from 'lucide-react'
import { blocksText, thinkingText, type Entry } from '@/stores/chat'
import { Button } from '@/components/ui/button'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { BlockView } from './chatBlocks'
import { MessageMenuContent, ToolMenuContent } from './messageContextMenu'
import { toolCardFor } from './toolCards'

export const EntryView = memo(function EntryViewImpl({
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
          <ContextMenu>
            <ContextMenuTrigger
              render={
                <div
                  tabIndex={-1}
                  className="max-w-md space-y-1 rounded-lg rounded-br-md bg-primary/10 px-4 py-2 outline-none"
                />
              }
            >
              {entry.blocks.map((block, index) => (
                <BlockView key={index} block={block} mode="plain" />
              ))}
            </ContextMenuTrigger>
            <MessageMenuContent text={text} />
          </ContextMenu>
          {text && <CopyButton text={text} />}
        </div>
      )
    }
    case 'assistant': {
      const thinking = thinkingText(entry.blocks)
      const text = blocksText(entry.blocks)
      return (
        <ContextMenu>
          <ContextMenuTrigger render={<div className="group flex gap-3 outline-none" tabIndex={-1} />}>
            <div className="flex-1 min-w-0 pt-1">
            {thinking && (
              <Button
                variant="ghost"
                size="xs"
                onClick={() => onToggle(entry.id)}
                className="mb-1 -ml-1 h-6 gap-2 px-1 text-muted-foreground"
              >
                {entry.thinkingOpen ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
                {active ? (
                  <Loader2 className="h-3 w-3 animate-spin" />
                ) : (
                  <Brain className="h-3 w-3" />
                )}
                <span>{active ? '思考中…' : '思考'}</span>
              </Button>
            )}
            {entry.thinkingOpen && thinking && (
              <ThinkingBody text={thinking} active={active} />
            )}
            {/* 正文 14px：和流式那一段（chatBlocks 的 Prose）同一档，落定时不跳行 */}
            <div className="text-base text-foreground leading-relaxed space-y-1">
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
          </ContextMenuTrigger>
          <MessageMenuContent text={text} />
        </ContextMenu>
      )
    }
    case 'tool': {
      // 名字 → 卡片：表在 toolCards.tsx，没注册的工具名吃默认卡
      const ToolCard = toolCardFor(entry.name)
      return (
        <ContextMenu>
          <ContextMenuTrigger render={<div className="group outline-none" tabIndex={-1} />}>
            {/* 表里存的是模块级组件，引用恒定，remount 不会发生；规则看不见表的内容 */}
            {/* eslint-disable-next-line react-hooks/static-components */}
            <ToolCard tool={entry} onToggle={onToggle} />
          </ContextMenuTrigger>
          <ToolMenuContent output={blocksText(entry.result)} argsJson={entry.argsJson} />
        </ContextMenu>
      )
    }
    case 'notice':
      return (
        <div className="ml-6 text-xs text-muted-foreground whitespace-pre-wrap bg-muted/40 rounded-md p-2">
          {entry.text}
        </div>
      )
    case 'error':
      return (
        <div className="ml-6 rounded-md bg-danger/10 px-3 py-2 text-xs text-danger">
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
    <Button
      variant="ghost"
      size="icon-xs"
      onClick={onCopy}
      title="复制"
      className="mt-1 self-start text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
    >
      {copied ? <Check className="h-3 w-3 text-success" /> : <Copy className="h-3 w-3" />}
    </Button>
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