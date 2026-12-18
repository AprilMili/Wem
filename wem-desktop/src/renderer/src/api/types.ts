/**
 * 协议类型一律取 api/generated 的生成物，这里只放协议里没有单独生成的那两个请求形状，
 * 外加几处仍从这里取名的转出。
 */

import type { AgentErrorNotification } from './generated/AgentErrorNotification'
import type { AgentEvent } from './generated/AgentEvent'
import type { ContentBlockView } from './generated/ContentBlockView'
import type { RuleValueView } from './generated/RuleValueView'
import type { SessionSummary } from './generated/SessionSummary'
import type { UserQuestionView } from './generated/UserQuestionView'

export type {
  AgentErrorNotification,
  AgentEvent,
  ContentBlockView,
  SessionSummary,
  UserQuestionView,
}

/** 用户审批四态（session.resolve_permission 的 decision；协议里没有单独生成这个类型） */
export type ApprovalDecision =
  | { action: 'allow_once' }
  | { action: 'allow_always'; rule: RuleValueView }
  | { action: 'deny' }
  | { action: 'deny_always'; rule: RuleValueView }

/** session.resolve_question 的 answers 元素：按问题的 id 交回选中的下标，custom 是自由文本 */
export interface QuestionAnswer {
  id: string
  selected: number[]
  custom?: string
}