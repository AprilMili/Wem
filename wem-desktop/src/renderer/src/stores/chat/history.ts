/**
 * 历史重建：协议消息页（AgentHistoryPageView）→ 界面条目（entriesOf）
 *
 * key 取自协议 seq，重建两次结果一致；工具结果按 tool_use id 回填到那条工具行，
 * 不认识的块留成 raw。
 */

import type { AgentHistoryPageView } from '@/api/generated/AgentHistoryPageView'
import type { ContentBlockView } from '@/api/generated/ContentBlockView'
import type { MessageView as ProtocolMessage } from '@/api/generated/MessageView'
import { type Block, type Entry, type ToolEntry, blocksText, formatArgs } from './entry.ts'

function asBlock(block: ContentBlockView): Block {
  switch (block.type) {
    case 'text':
      return { kind: 'text', text: block.text }
    case 'thinking':
      return { kind: 'thinking', text: block.text }
    case 'image':
      return { kind: 'image', path: block.path }
    default: {
      // 类型上到不了这里（联合里只剩 tool_use / tool_result，它们另走分支），
      // 但线上可能出现更新的块类型：保留原文比丢掉更能说明「这里少显示了一段」。
      const unknown = block as { type: string }
      return { kind: 'raw', blockType: unknown.type, json: JSON.stringify(block) }
    }
  }
}

/** 一页历史里的消息，重建成界面上的条目。key 取自协议，重建两次结果一致 */
export function entriesOf(history: AgentHistoryPageView): Entry[] {
  const entries: Entry[] = []
  /** 工具行按 tool_use id 索引：结果在后面的消息里回来时按它回填 */
  const tools = new Map<string, ToolEntry>()
  for (const item of history.entries) {
    // 压缩边界 / 清空 / 回退 / 运行终态不进时间线
    if (item.type === 'message') pushMessage(entries, tools, item.seq, item.message)
  }
  return entries
}

function pushMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  // 角色由消息语义类别决定：助手回复归 Wem，system 发送者不进时间线，其余归用户
  if (message.kind === 'assistant') {
    pushAssistantMessage(entries, tools, seq, message)
    return
  }
  if (message.sender === 'system') return
  pushUserMessage(entries, tools, seq, message)
}

function pushAssistantMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  const blocks: Block[] = []
  const calls: ToolEntry[] = []
  for (const block of message.content) {
    if (block.type === 'tool_use') {
      blocks.push({ kind: 'tool-ref', toolUseId: block.id })
      calls.push({
        kind: 'tool',
        id: block.id,
        name: block.name,
        argsSummary: formatArgs(block.input),
        argsJson: JSON.stringify(block.input, null, 2),
        status: 'running',
        result: [],
        artifact: null,
      })
      continue
    }
    if (block.type === 'tool_result') {
      // 助手消息里不该有结果块；历史是外部数据，能对上就回填，对不上不猜
      fillResult(tools.get(block.tool_use_id), block)
      continue
    }
    const block0 = asBlock(block)
    if (block0.kind === 'text' && !block0.text) continue
    blocks.push(block0)
  }
  // 只有工具引用的消息不单独成行：工具卡片自己就是那一行
  if (blocks.some((block) => block.kind !== 'tool-ref')) {
    entries.push({ kind: 'assistant', id: `m${seq}`, blocks })
  }
  for (const call of calls) {
    tools.set(call.id, call)
    entries.push(call)
  }
}

function pushUserMessage(
  entries: Entry[],
  tools: Map<string, ToolEntry>,
  seq: number,
  message: ProtocolMessage,
): void {
  const blocks: Block[] = []
  for (const block of message.content) {
    if (block.type === 'tool_result') {
      fillResult(tools.get(block.tool_use_id), block)
      continue
    }
    if (block.type === 'tool_use') {
      // 用户消息里不该有调用；保留成 raw 而不是丢掉（有东西发生过，只是不认识）
      blocks.push({ kind: 'raw', blockType: block.type, json: JSON.stringify(block) })
      continue
    }
    const block0 = asBlock(block)
    if (block0.kind === 'text' && !block0.text) continue
    blocks.push(block0)
  }
  // 只带工具结果的消息不是用户说的话，不占一行
  if (blocks.length === 0) return
  const text = blocksText(blocks)
  if (blocks.every((block) => block.kind === 'text') && text.startsWith('[Summary of earlier conversation')) {
    entries.push({ kind: 'notice', id: `m${seq}`, text: '␡ ' + text })
    return
  }
  entries.push({ kind: 'user', id: `m${seq}`, blocks })
}

function fillResult(
  tool: ToolEntry | undefined,
  block: Extract<ContentBlockView, { type: 'tool_result' }>,
): void {
  if (tool === undefined) return
  tool.status = block.is_error ? 'error' : 'done'
  tool.result = block.content.map(asBlock)
  tool.artifact = block.artifact
  tool.taskId = block.task_id
  // 错误是用户最要看的：默认就展开
  if (tool.status === 'error' && tool.open === undefined) tool.open = true
}