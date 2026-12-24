/**
 * Agent API — AI Agent 客户端（WebSocket + JSON-RPC）
 *
 * 所有 agent 操作（session / chat / 审批 / abort / config）都通过 wsClient.rpc 走 WS 的
 * JSON-RPC method；流式事件通过 wsClient.onNotification(rpcNotifications.agent_event) 订阅。
 * 协议类型一律取 api/generated 的生成物。
 */

import { RpcError, wsClient } from './wsClient'
import type { AgentSnapshotView } from './generated/AgentSnapshotView'
import type { CreatedSession } from './generated/CreatedSession'
import type { McpServerConfig } from './generated/McpServerConfig'
import type { McpStatus } from './generated/McpStatus'
import type { ModelListView } from './generated/ModelListView'
import type { PermissionRuleView } from './generated/PermissionRuleView'
import type { QuestionReplyView } from './generated/QuestionReplyView'
import type { QuestionAnswerView } from './generated/QuestionAnswerView'
import type { ProviderModelsView } from './generated/ProviderModelsView'
import type { RuleValueView } from './generated/RuleValueView'
import type { SessionListView } from './generated/SessionListView'
import type { SessionSnapshot } from './generated/SessionSnapshot'
import type { SessionSummary } from './generated/SessionSummary'
import type { ThinkingLevelConfig } from './generated/ThinkingLevelConfig'
import { rpcMethods } from './generated/rpcMethods'
import { adoptSnapshot, cursorOf } from './resume'

/** 协议里主 agent 固定叫 main */
const MAIN_AGENT = 'main'

/** session.subscribe / agent.subscribe 回的 -32001：这条会话已经不存在 */
const SESSION_NOT_FOUND = -32001

/** 会话已经不在了（被删/销毁）：调用方忘掉订阅，不再等下次重连重试；别的错误可以留着再试 */
export function isSessionGone(error: unknown): boolean {
  return error instanceof RpcError && error.code === SESSION_NOT_FOUND
}

// ─── 模型配置读写（设置界面表单） ───────────────────────────────

/** 单个模型条目：字符串形态或带 vision/ctx 声明的对象形态（与后端 ModelInfo 同构） */
export type ModelEntry = string | { id: string; vision?: boolean; ctx?: number }

export interface ProviderConfig {
  id: string
  name?: string
  base_url?: string
  protocol?: 'chat' | 'anthropic_messages' | 'responses'
  /** 打码值（***尾4）表示「已设置，未修改」；空串 = 清除；其他 = 新 key */
  api_key?: string
  /** 环境变量名（高级用法：key 不落盘，从环境变量读） */
  env_key?: string
  models?: ModelEntry[]
}

export interface AgentSettingsForm {
  model?: string
  max_tokens?: number
  endpoints: ProviderConfig[]
  /** MCP server 列表（设置 → MCP 表单管理；这里只为读回时带上） */
  mcp_servers?: McpServerConfig[]
}

/** 读模型配置（api_key 已打码） */
export async function readAgentSettings(): Promise<AgentSettingsForm> {
  const r = await wsClient.rpc<{ agent: AgentSettingsForm }>(rpcMethods.agent_config_read)
  return r.agent ?? { endpoints: [] }
}

/**
 * 保存模型配置（合并语义：只写 endpoints / model / max_tokens，
 * wem.json 里其他内容不动）。保存即热重载，下一轮对话生效；
 * 配置错误在这里直接抛出（表单当场显示）。
 *
 * 只发这三个字段：readAgentSettings 读回来的整段里还有 mcp_servers、hooks
 * 等别的东西，原样回传会让「保存模型配置」顺带改写别的段的管理权
 */
export async function writeAgentSettings(agent: AgentSettingsForm): Promise<void> {
  await wsClient.rpc(rpcMethods.agent_config_write, {
    agent: {
      endpoints: agent.endpoints,
      model: agent.model,
      max_tokens: agent.max_tokens,
    },
  })
}

// ─── MCP server 配置（设置 → MCP）──────────────────────────────

/** 读 MCP server 列表（agent.config.read 的 mcp_servers 一节） */
export async function readMcpServers(): Promise<McpServerConfig[]> {
  const agent = await readAgentSettings()
  return agent.mcp_servers ?? []
}

/**
 * 保存 MCP server 列表：只写 agent.mcp_servers 这一节，wem.json 其余内容不动。
 * 保存即热重载（新加的连上、删掉的断开、改了配置的重连），不用重启；
 * 名字/形态/url/头名不合法时 daemon 在落盘前就拒，错误在这里抛给表单
 */
export async function writeMcpServers(servers: McpServerConfig[]): Promise<void> {
  await wsClient.rpc(rpcMethods.agent_config_write, { agent: { mcp_servers: servers } })
}

/** MCP server 最近一次连不上的原因（键是 server 名；没有条目 = 这个 server 正常） */
export async function readMcpStatus(): Promise<Record<string, string>> {
  const r = await wsClient.rpc<McpStatus>(rpcMethods.agent_mcp_status)
  return r.failures ?? {}
}

export async function listModels(): Promise<string[]> {
  const r = await wsClient.rpc<ModelListView>(rpcMethods.agent_model_list)
  return (r.models ?? []).map((entry) => entry.model)
}

/** 模型清单条目（`<端点 id>/<模型>`）的模型部分：按第一个 `/` 切开取后半；裸名原样返回 */
export function modelPart(entry: string): string {
  const slash = entry.indexOf('/')
  return slash < 0 ? entry : entry.slice(slash + 1)
}

/** 清单条目是不是当前模型：会话配置里存的是最短写法（全目录唯一时是裸名），条目是选择串 */
export function modelMatches(entry: string, model: string): boolean {
  return entry === model || modelPart(entry) === model
}

/**
 * 从服务商拉取可用模型列表（服务端用表单当前的地址/协议探测，key 的
 * 打码值还原成已保存真值）。拉取成功 = 地址和 key 都配对了（兼作连接
 * 测试），失败抛人话错误给表单显示。
 */
export async function listProviderModels(
  provider: Pick<ProviderConfig, 'id' | 'protocol' | 'base_url' | 'api_key'>,
): Promise<string[]> {
  const r = await wsClient.rpc<ProviderModelsView>(rpcMethods.agent_endpoint_models, { provider })
  return r.models ?? []
}

/**
 * 更新会话模型设置（一个 RPC 两个可选维度：模型与思考档位，
 * 至少传一个）。thinking 传 null = 跟随下层（模型 > 端点 > 全局）。运行时覆盖，
 * daemon 重启后回到会话创建快照。
 */
export async function setSessionModel(
  sessionId: string,
  settings: { model?: string; thinking?: ThinkingLevelConfig | null },
): Promise<void> {
  await wsClient.rpc(rpcMethods.sessions_set_model, { session_id: sessionId, ...settings })
}

// ─── Session API ───────────────────────────────────────────────

export interface CreateSessionOpts {
  model?: string
  /** 会话归属的文件夹（绝对路径；不给 = 不归属任何文件夹，也就是全局助手） */
  folder?: string
  /** true = 全局助手会话（folder 归 NULL；锚点由 daemon 填 ~/.wem/workspace） */
  global?: boolean
  /** 思考档位（off/low/medium/high；缺省 = 跟随下层） */
  thinking?: ThinkingLevelConfig
}

/** 创建会话；后端返回 session_id（权限模式恒为 bypass，没有可下发的字段） */
export async function createSession(opts?: CreateSessionOpts): Promise<{ sessionId: string }> {
  const r = await wsClient.rpc<CreatedSession>(rpcMethods.sessions_create, {
    model: opts?.model,
    folder: opts?.folder,
    global: opts?.global,
    thinking: opts?.thinking,
  })
  return { sessionId: r.session_id }
}

export async function destroySession(id: string): Promise<void> {
  await wsClient.rpc(rpcMethods.sessions_destroy, { session_id: id })
}

/** 会话摘要列表（folder 过滤：传文件夹只看该文件夹；缺省全部） */
export async function listSessionSummaries(folder?: string): Promise<SessionSummary[]> {
  const r = await wsClient.rpc<SessionListView>(rpcMethods.sessions_list, {
    folder: folder || undefined,
  })
  return r.sessions ?? []
}

/**
 * 建立 Session 订阅并取快照。默认带上「看到第几条了」：内核补得上就接着补发（同一条视图断线重连用）。
 * 切到另一条视图时传 resume: false 不带位置：要的是一份全量快照，带了位置补发的那段会在全量上再叠一遍
 */
export async function subscribeSession(id: string, options: { resume?: boolean } = {}): Promise<SessionSnapshot> {
  const snapshot = await wsClient.rpc<SessionSnapshot>(rpcMethods.session_subscribe, {
    session_id: id,
    since: options.resume === false ? undefined : cursorOf(id, MAIN_AGENT),
  })
  adoptSnapshot(id, MAIN_AGENT, snapshot.main_agent)
  return snapshot
}

export async function subscribeAgent(
  sessionId: string,
  agentId: string,
): Promise<AgentSnapshotView> {
  const snapshot = await wsClient.rpc<AgentSnapshotView>(rpcMethods.agent_subscribe, {
    session_id: sessionId,
    agent_id: agentId,
    since: cursorOf(sessionId, agentId),
  })
  adoptSnapshot(sessionId, agentId, snapshot)
  return snapshot
}

/** 退订会话：停掉 daemon 侧为这条连接转发的名册与主 agent 事件。订阅归连接、不随视图释放 */
export async function unsubscribeSession(sessionId: string): Promise<void> {
  await wsClient.rpc(rpcMethods.session_unsubscribe, { session_id: sessionId })
}

/** 退订单个成员的事件流（选中成员切走之后） */
export async function unsubscribeAgent(sessionId: string, agentId: string): Promise<void> {
  await wsClient.rpc(rpcMethods.agent_unsubscribe, { session_id: sessionId, agent_id: agentId })
}

// ─── Chat ──────────────────────────────────────────────────────

export async function abortSession(sessionId: string): Promise<void> {
  await wsClient.rpc(rpcMethods.session_abort, { session_id: sessionId })
}

/** 发消息（事件经常驻 agent.event 订阅消费；request_id 缺省走无幂等路径） */
export async function sendMessage(sessionId: string, message: string): Promise<void> {
  await wsClient.rpc(rpcMethods.session_send, { session_id: sessionId, message })
}

export async function sendSubAgentMessage(
  sessionId: string,
  agentId: string,
  message: string,
): Promise<void> {
  await wsClient.rpc(rpcMethods.session_send_to_sub_agent, {
    session_id: sessionId,
    agent_id: agentId,
    message,
  })
}

export async function cancelAgent(sessionId: string, agentId: string): Promise<void> {
  await wsClient.rpc(rpcMethods.agent_cancel, { session_id: sessionId, agent_id: agentId })
}

/** 手动压缩上下文（/compact） */
export async function compactSession(sessionId: string): Promise<void> {
  await wsClient.rpc(rpcMethods.session_compact, { session_id: sessionId })
}

/** 权限规则快照（/permissions） */
export async function listPermissions(sessionId: string): Promise<PermissionRuleView[]> {
  const r = await wsClient.rpc<{ rules: PermissionRuleView[] }>(rpcMethods.session_permissions, {
    session_id: sessionId,
  })
  return r.rules ?? []
}

/** 用户审批四态（session.resolve_permission 的 decision；协议里没有单独生成这个类型） */
export type ApprovalDecision =
  | { action: 'allow_once' }
  | { action: 'allow_always'; rule: RuleValueView }
  | { action: 'deny' }
  | { action: 'deny_always'; rule: RuleValueView }

export async function resolvePermission(
  sessionId: string,
  approvalId: string,
  decision: ApprovalDecision,
): Promise<void> {
  await wsClient.rpc(rpcMethods.session_resolve_permission, {
    session_id: sessionId,
    approval_id: approvalId,
    decision,
  })
}

export async function resolveQuestions(
  sessionId: string,
  answers: QuestionAnswerView[] | null,
): Promise<void> {
  // null 是「跳过」：没答的题交空答案、结束原因标 dismissed，模型才分得清「用户没答」
  const reply: QuestionReplyView =
    answers === null ? { answers: [], resolution: 'dismissed' } : { answers, resolution: 'answered' }
  await wsClient.rpc(rpcMethods.session_resolve_question, {
    session_id: sessionId,
    reply,
  })
}
