/**
 * 设置面板与 daemon 的接口：wem.json 的 [agent] 段 ←→ 表单状态
 *
 * 三个后端方法（wem-rs：api/methods/agent.rs + wem-protocol/src/settings/provider.rs）：
 * - agent.config.read：读 [agent] 段，api_key 打码成 ***尾4（原文不出 daemon）
 * - agent.config.write：覆盖 endpoints / model / max_tokens / mcp_servers；本面板
 *   只交前三个，mcp_servers 与 hooks 等其余内容 daemon 原样保留；打码 key 原样传回 =
 *   还原已存真值，空串 = 清掉明文 key；写完 daemon 热重载
 * - agent.endpoint.models：用表单当前地址与协议探测模型列表（兼作连通测试）
 */
import type { AgentSectionView } from '../generated/AgentSectionView'
import type { ProviderModelsView } from '../generated/ProviderModelsView'
import { MASKED_KEY_PREFIX } from '../generated/protocolConstants'
import { rpcMethods } from '../generated/rpcMethods'
import { settingsRpc } from './settingsBridge'

/** 合法值 = wem-protocol 的 ModelApiKind::ALL（serde snake_case 名） */
export const WIRE_OPTIONS = [
  { value: 'chat', label: 'Chat Completions' },
  { value: 'responses', label: 'Responses' },
  { value: 'anthropic_messages', label: 'Anthropic Messages' },
] as const

export type Wire = (typeof WIRE_OPTIONS)[number]['value']

/** agent.max_tokens 缺省值（AgentSettings::default 的 16384） */
const DEFAULT_MAX_TOKENS = 16384

export interface ModelForm {
  id: string
  /** 上下文窗口（token 数）；空 = 未声明，用全局默认 */
  ctx: string
  /** 支持图片输入（多模态） */
  vision: boolean
}

export interface ProviderForm {
  /** 路由键（配置切换、打码 key 还原都靠它） */
  id: string
  name: string
  baseUrl: string
  protocol: Wire
  /** 用户新输入的 key；空 = 没动过 */
  apiKey: string
  /** 用户按了清除：保存时回传空串（daemon 语义 = 清掉明文 key） */
  clearKey: boolean
  /** 已保存 key 的打码值（null = 本来没存 key），未改动时原样回传 */
  savedMask: string | null
  envKey: string
  models: ModelForm[]
  /** 原始 JSON：表单不管的字段（headers、思考档位等）保存时原样带回 */
  raw: Record<string, unknown>
  /** 既有 provider 的 id 不许改：改了就匹配不到旧 key、路由也断 */
  idLocked: boolean
}

export interface SettingsForm {
  model: string
  maxTokens: string
  endpoints: ProviderForm[]
}

export function blankProvider(): ProviderForm {
  return {
    id: '',
    name: '',
    baseUrl: '',
    protocol: 'chat',
    apiKey: '',
    clearKey: false,
    savedMask: null,
    envKey: '',
    models: [],
    raw: {},
    idLocked: false,
  }
}

export function wireLabel(wire: Wire): string {
  return WIRE_OPTIONS.find((option) => option.value === wire)?.label ?? wire
}

/** 所有端点的模型选择串（`<端点>/<模型>`，去重保序；默认模型下拉用） */
export function allModelIds(form: SettingsForm): string[] {
  const seen = new Set<string>()
  for (const provider of form.endpoints) {
    for (const model of provider.models) {
      const id = model.id.trim()
      const endpoint = provider.id.trim()
      if (id && endpoint) seen.add(`${endpoint}/${id}`)
    }
  }
  return [...seen]
}

// ─── 读：daemon JSON → 表单 ─────────────────────────────────────

function str(value: unknown): string {
  return typeof value === 'string' ? value : ''
}

function parseWire(value: string): Wire {
  return WIRE_OPTIONS.find((option) => option.value === value)?.value ?? 'chat'
}

function parseModels(value: unknown): ModelForm[] {
  if (!Array.isArray(value)) return []
  return value.map((entry): ModelForm => {
    // 两种写法：纯字符串 id，或 {id, vision, ctx} 能力声明对象
    if (typeof entry === 'string') return { id: entry, ctx: '', vision: false }
    const obj = (entry ?? {}) as Record<string, unknown>
    const ctx = obj.ctx
    return {
      id: str(obj.id),
      ctx: typeof ctx === 'number' ? String(ctx) : '',
      vision: obj.vision === true,
    }
  })
}

function parseProvider(value: unknown): ProviderForm {
  const obj = (value ?? {}) as Record<string, unknown>
  const id = str(obj.id)
  const apiKey = str(obj.api_key)
  return {
    id,
    name: str(obj.name),
    baseUrl: str(obj.base_url),
    protocol: parseWire(str(obj.protocol)),
    apiKey: '',
    clearKey: false,
    savedMask: apiKey.startsWith(MASKED_KEY_PREFIX) ? apiKey : null,
    envKey: str(obj.env_key),
    models: parseModels(obj.models),
    raw: { ...obj },
    idLocked: id !== '',
  }
}

export function parseAgentConfig(agent: unknown): SettingsForm {
  const section = (agent ?? {}) as Record<string, unknown>
  const endpoints = Array.isArray(section.endpoints)
    ? section.endpoints.map(parseProvider)
    : []
  return {
    model: str(section.model),
    // 文件里没写 = 内核用它自己的默认值；保存时落成显式值
    maxTokens:
      typeof section.max_tokens === 'number'
        ? String(section.max_tokens)
        : String(DEFAULT_MAX_TOKENS),
    endpoints: endpoints.length ? endpoints : [blankProvider()],
  }
}

// ─── 写：表单 → daemon JSON ─────────────────────────────────────

/** 表单里的 key 该往线上送什么：打码值 = 没改，空串 = 清除 */
function wireApiKey(provider: ProviderForm): string {
  if (provider.clearKey) return ''
  const typed = provider.apiKey.trim()
  return typed || provider.savedMask || ''
}

function modelToJson(model: ModelForm): unknown {
  const id = model.id.trim()
  const ctx = model.ctx.trim()
  // 无能力声明 = 纯字符串（与内核两种写法对齐，别给 wem.json 添噪音）
  if (!model.vision && !ctx) return id
  return { id, ...(model.vision ? { vision: true } : {}), ...(ctx ? { ctx: Number(ctx) } : {}) }
}

function providerToJson(provider: ProviderForm): Record<string, unknown> {
  return {
    // 从未展示的字段出发再覆盖：不认识的能力声明不会被表单删掉
    ...provider.raw,
    id: provider.id.trim(),
    name: provider.name.trim(),
    base_url: provider.baseUrl.trim(),
    protocol: provider.protocol,
    api_key: wireApiKey(provider),
    env_key: provider.envKey.trim(),
    models: provider.models
      .filter((model) => model.id.trim())
      .map(modelToJson),
  }
}

export function toWritePayload(form: SettingsForm): { agent: Record<string, unknown> } {
  return {
    agent: {
      endpoints: form.endpoints.map(providerToJson),
      model: form.model,
      max_tokens: Number(form.maxTokens.trim()),
    },
  }
}

/** 保存前的人话校验（返回 null = 通过） */
export function validateSettings(form: SettingsForm): string | null {
  if (form.endpoints.length === 0) return '至少保留一个端点'
  const ids = new Set<string>()
  for (const provider of form.endpoints) {
    const id = provider.id.trim()
    if (!id) return '供应商 id 不能为空（它是路由键）'
    if (ids.has(id)) return `供应商 id 重复：${id}`
    ids.add(id)
    if (!provider.baseUrl.trim()) return `${id}：接口地址 base_url 不能为空`
    for (const model of provider.models) {
      if (!model.id.trim()) return `${id}：模型 id 不能为空（删掉空行或填上名字）`
      if (model.ctx.trim() && !/^\d+$/.test(model.ctx.trim())) {
        return `${id} / ${model.id.trim()}：上下文窗口必须是整数 token 数`
      }
    }
  }
  const maxTokens = form.maxTokens.trim()
  if (!/^\d+$/.test(maxTokens) || Number(maxTokens) === 0) {
    return 'max_tokens 必须是正整数'
  }
  // 选择串形状：`<端点或路由>/<模型>`；缺 `/` 或模型段为空不落盘
  const selected = form.model.trim()
  const slash = selected.indexOf('/')
  if (slash <= 0 || slash === selected.length - 1) {
    return '模型要写成 "<端点或路由>/<模型>"（例：openai/gpt-4o 或 auto/gpt-4o）'
  }
  const models = allModelIds(form)
  if (models.length === 0) return '还没有模型：先添加（或从服务商拉取）至少一个模型'
  if (!models.includes(form.model)) {
    return '默认模型：从底栏下拉里选一个（当前值不在任何供应商的模型列表里）'
  }
  return null
}

// ─── 三个后端调用 ──────────────────────────────────────────────

export async function readSettings(): Promise<SettingsForm> {
  const result = await settingsRpc<AgentSectionView>(rpcMethods.agent_config_read)
  return parseAgentConfig(result.agent)
}

/** 保存后重读：打码值、落盘后的真实状态都以 daemon 为准（同时是清 dirty 的基线） */
export async function saveSettings(form: SettingsForm): Promise<SettingsForm> {
  await settingsRpc(rpcMethods.agent_config_write, toWritePayload(form))
  return readSettings()
}

export async function probeModels(provider: ProviderForm): Promise<string[]> {
  const result = await settingsRpc<ProviderModelsView>(rpcMethods.agent_endpoint_models, {
    provider: {
      id: provider.id.trim(),
      protocol: provider.protocol,
      base_url: provider.baseUrl.trim(),
      api_key: wireApiKey(provider),
    },
  })
  return (result.models ?? []).map((id) => id.trim()).filter(Boolean)
}

/** 拉取结果并进现有模型：已有 id 保留（含手填的 ctx），只追加没见过的 */
export function mergeFetchedModels(
  models: ModelForm[],
  fetched: string[],
): { models: ModelForm[]; added: number } {
  const known = new Set(models.map((model) => model.id.trim()))
  const next = [...models]
  let added = 0
  for (const id of fetched) {
    if (known.has(id)) continue
    known.add(id)
    next.push({ id, ctx: '', vision: false })
    added += 1
  }
  return { models: next, added }
}