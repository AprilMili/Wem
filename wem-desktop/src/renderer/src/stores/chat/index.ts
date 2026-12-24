/**
 * 对话域入口（stores/chat）：助手与文件夹对话共用的纯逻辑，两个 store 与面板只从这里 import。
 *
 * 一块一个概念：entry 条目与上下文形状、history 历史重建、events 事件归约、
 * thinking 思考档位、readiness 自检显示词、shard 会话分片规则、controls 两边共用的动作。
 */

export {
  type Block,
  type Entry,
  type ToolEntry,
  type PendingApproval,
  type SessionContext,
  emptyContext,
  localEntryId,
  blocksText,
  thinkingText,
  hasThinking,
} from './entry'
export { entriesOf } from './history'
export { applyEvent, errorToEvent } from './events'
export { type ThinkingLevel, THINKING_OPTIONS, thinkingToRpc } from './thinking'
export { readinessLine } from './readiness'
export {
  type ChatShard,
  type ShardEvent,
  emptyShard,
  findShardKey,
  patchShard,
  patchShardsOfSession,
  removeShardsOfSession,
  markSessionGone,
  fillEmptyModel,
  isRunActive,
  shardFromSnapshot,
  applyShardEvent,
} from './shard'
export { type ChatShardHost, type ChatControls, chatControls } from './controls'
export {
  createTabSubscriptions,
  createSessionSubscriptions,
  type TabSubscriptions,
  type SubscriptionIO,
  type SessionSubscriptions,
  type SessionSubscriptionIO,
  type SessionSubscriptionBook,
  type ApplySessionSnapshot,
} from './subscriptions'