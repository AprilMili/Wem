/**
 * ModelSettings — 模型配置表单（服务商增删改 + 默认模型 + 保存）
 *
 * 保存是合并语义：只写 endpoints / model / max_tokens 三个字段，
 * wem.json 里手写的其他内容（hooks、mcp_servers 等）不会被碰。
 * 保存即热重载：正在进行的回复不中断，下一轮对话用新配置。
 *
 * API key 显示打码值（***尾4）：不改就原样传回，daemon 端还原成旧值；
 * 清空输入框 = 删除 key（改用 env_key 环境变量）；输入新值 = 覆盖。
 */

import { useCallback, useEffect, useId, useState } from 'react'
import { Plus, Trash2, Save, Loader2, CloudDownload } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { IconButton } from '@/components/ui/icon-button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import {
  readAgentSettings, writeAgentSettings, listProviderModels,
  type AgentSettingsForm, type ProviderConfig,
} from '@/api/agent'
import { modelChoices, validateModelForm } from './modelRules'
import { SettingsPanelHeader } from './SettingsPanelHeader'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** 端点协议选项（与后端 ModelApiKind 枚举一一对应，snake_case 序列化） */
const WIRE_OPTIONS: Array<{ value: NonNullable<ProviderConfig['protocol']>; label: string }> = [
  { value: 'chat', label: 'Chat（OpenAI 兼容：glm / kimi / qwen / ollama…）' },
  { value: 'responses', label: 'Responses（OpenAI 新协议：deepseek…）' },
  { value: 'anthropic_messages', label: 'Messages（Anthropic：Claude）' },
]

const WIRE_ITEMS = WIRE_OPTIONS.map((option) => ({ value: option.value, label: option.label }))

/** 表单内的模型行（把后端双形态统一成结构化） */
interface ModelRow { id: string; vision: boolean; ctx?: number }

interface Feedback { ok: boolean; text: string }

export function ModelSettings() {
  const [form, setForm] = useState<AgentSettingsForm>({ endpoints: [] })
  const [baseline, setBaseline] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [message, setMessage] = useState<Feedback | null>(null)
  const [savedIds, setSavedIds] = useState<Set<string>>(new Set())

  const load = useCallback(async (silent = false): Promise<void> => {
    if (!silent) setLoading(true)
    try {
      const agent = await readAgentSettings()
      setForm(agent)
      setSavedIds(new Set(agent.endpoints.map((p) => p.id)))
      setBaseline(JSON.stringify(agent))
    } catch (e) {
      setMessage({ ok: false, text: `读取失败：${describe(e)}` })
    } finally {
      if (!silent) setLoading(false)
    }
  }, [])

  useEffect(() => { void load() }, [load])

  /** 改表单同时清掉上一次的保存回执：那是改之前那次的结果 */
  const editForm = (updater: (previous: AgentSettingsForm) => AgentSettingsForm): void => {
    setForm(updater)
    setMessage(null)
  }

  const patchProvider = (idx: number, patch: Partial<ProviderConfig>): void => {
    editForm((f) => ({
      ...f,
      endpoints: f.endpoints.map((p, i) => (i === idx ? { ...p, ...patch } : p)),
    }))
  }

  const addProvider = (): void => {
    editForm((f) => ({
      ...f,
      endpoints: [...f.endpoints, { id: '', protocol: 'chat', base_url: '', models: [] }],
    }))
  }

  const removeProvider = (idx: number): void => {
    editForm((f) => ({ ...f, endpoints: f.endpoints.filter((_, i) => i !== idx) }))
  }

  /** 模型行编辑（在某个服务商下增删改） */
  const setModels = (idx: number, rows: ModelRow[]): void => {
    patchProvider(idx, { models: rows })
  }

  const handleSave = async (): Promise<void> => {
    const invalid = validateModelForm(form)
    if (invalid !== null) {
      setMessage({ ok: false, text: invalid })
      return
    }
    setSaving(true)
    setMessage(null)
    try {
      await writeAgentSettings(form)
      setMessage({ ok: true, text: '已保存并生效——进行中的回复不中断，下一轮对话用新配置' })
      await load(true)
    } catch (e) {
      setMessage({ ok: false, text: `保存失败：${describe(e)}` })
    } finally {
      setSaving(false)
    }
  }

  const dirty = baseline !== null && JSON.stringify(form) !== baseline
  const choices = modelChoices(form.endpoints, form.model)
  const modelItems = choices.map((model) => ({ value: model, label: model }))

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <SettingsPanelHeader title="Agent">
        {!loading && (
          <>
            <Button type="button" variant="ghost" size="xs" className="text-muted-foreground" onClick={addProvider}>
              <Plus /> 添加服务商
            </Button>
            {dirty && !saving && <span className="text-xs text-muted-foreground">有未保存的修改</span>}
            <Button onClick={() => void handleSave()} disabled={saving} size="sm" className="gap-2">
              {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
              保存
            </Button>
          </>
        )}
      </SettingsPanelHeader>
      {/* 保存回执 / 校验与读取失败共用一个提示槽位，高度不跳 */}
      <div className="flex min-h-4 shrink-0 items-center gap-3 text-xs">
        {message !== null && (
          <p
            role={message.ok ? 'status' : 'alert'}
            className={`min-w-0 select-text ${message.ok ? 'text-muted-foreground' : 'text-danger'}`}
          >
            {message.text}
          </p>
        )}
      </div>
      {loading ? (
        <div className="flex flex-1 items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" /> 读取配置中…
        </div>
      ) : (
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto pr-1 pb-1">
          {/* 服务商列表 */}
          {form.endpoints.map((p, idx) => (
            <ProviderCard
              key={idx}
              provider={p}
              idLocked={savedIds.has(p.id)}
              onChange={(patch) => patchProvider(idx, patch)}
              onModels={(rows) => setModels(idx, rows)}
              onRemove={() => removeProvider(idx)}
            />
          ))}

          {/* 全局：默认模型 + max_tokens */}
          <div className="space-y-3 rounded-md bg-muted/30 p-3">
        <div className="space-y-2">
          <Label htmlFor="model-default" className="text-xs">默认模型</Label>
          <Select
            items={modelItems}
            value={form.model ?? null}
            onValueChange={(value) => editForm((f) => ({ ...f, model: value ?? undefined }))}
          >
            <SelectTrigger id="model-default">
              <SelectValue placeholder="（选择模型）" />
            </SelectTrigger>
            <SelectContent>
              {choices.length === 0 ? (
                <p className="px-2 py-1.5 text-xs text-muted-foreground">还没有模型：先在上面填写服务商与模型</p>
              ) : (
                choices.map((model) => (
                  <SelectItem key={model} value={model}>{model}</SelectItem>
                ))
              )}
            </SelectContent>
          </Select>
          <p className="text-xs text-muted-foreground">
            新会话用它；已有会话的模型在各会话里单独切换
          </p>
        </div>
        <div className="space-y-2">
          <Label htmlFor="model-max-tokens" className="text-xs">单次回复最大 token</Label>
          <Input
            id="model-max-tokens"
            type="number"
            min={1}
            step={1}
            placeholder="（留空用默认值）"
            value={form.max_tokens ?? ''}
            onChange={(event) => {
              const value = event.target.value
              editForm((f) => ({
                ...f,
                max_tokens: value === '' ? undefined : Number(value),
              }))
            }}
          />
        </div>
          </div>
        </div>
      )}
    </div>
  )
}

// ─── 服务商卡片 ───────────────────────────────────────────────

function ProviderCard({
  provider, idLocked, onChange, onModels, onRemove,
}: {
  provider: ProviderConfig
  /** 已保存过的 id 锁定（id 是旧 key 的匹配依据，改了会导致 key 还原失败） */
  idLocked: boolean
  onChange: (patch: Partial<ProviderConfig>) => void
  onModels: (rows: ModelRow[]) => void
  onRemove: () => void
}) {
  const uid = useId()
  const rows: ModelRow[] = (provider.models ?? []).map((m) =>
    typeof m === 'string'
      ? { id: m, vision: false }
      : { id: m.id, vision: m.vision === true, ctx: m.ctx },
  )
  const [fetching, setFetching] = useState(false)
  const [fetchMsg, setFetchMsg] = useState<Feedback | null>(null)

  /** 从服务商拉取模型列表（用表单当前的地址和 key 探测；成功兼作连接测试） */
  const handleFetch = async (): Promise<void> => {
    setFetching(true)
    setFetchMsg(null)
    try {
      const models = await listProviderModels({
        id: provider.id,
        protocol: provider.protocol,
        base_url: provider.base_url,
        api_key: provider.api_key,
      })
      const known = new Set(rows.map((r) => r.id))
      const fresh = models.filter((m) => !known.has(m)).map((id) => ({ id, vision: false }))
      onModels([...rows, ...fresh])
      setFetchMsg({
        ok: true,
        text: fresh.length < models.length
          ? `拉取到 ${models.length} 个模型（新增 ${fresh.length}）`
          : `已添加 ${models.length} 个模型`,
      })
    } catch (e) {
      setFetchMsg({ ok: false, text: `拉取失败：${describe(e)}` })
    } finally {
      setFetching(false)
    }
  }

  return (
    <div className="space-y-3 rounded-md bg-muted/30 p-3">
      <div className="flex items-center justify-between gap-2">
        <p className="min-w-0 truncate text-xs font-medium text-foreground">
          {provider.name?.trim() || provider.id.trim() || '（未命名服务商）'}
        </p>
        <IconButton aria-label="删除此服务商" title="删除此服务商" onClick={onRemove} className="shrink-0 hover:text-danger">
          <Trash2 aria-hidden="true" />
        </IconButton>
      </div>
      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <Label htmlFor={`${uid}-id`} className="text-xs">标识（id）</Label>
          <Input
            id={`${uid}-id`}
            value={provider.id}
            readOnly={idLocked}
            placeholder="deepseek"
            title={idLocked ? '已保存的服务商标识不能改：api_key 按它还原' : undefined}
            onChange={(e) => onChange({ id: e.target.value })}
            className={`font-mono text-xs ${idLocked ? 'text-muted-foreground' : ''}`}
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${uid}-name`} className="text-xs">显示名（可选）</Label>
          <Input
            id={`${uid}-name`}
            value={provider.name ?? ''}
            placeholder="DeepSeek"
            onChange={(e) => onChange({ name: e.target.value })}
          />
        </div>
      </div>

      <div className="space-y-1">
        <Label htmlFor={`${uid}-protocol`} className="text-xs">协议</Label>
        <Select
          items={WIRE_ITEMS}
          value={provider.protocol ?? 'chat'}
          onValueChange={(value) =>
            onChange({ protocol: (value ?? 'chat') as ProviderConfig['protocol'] })
          }
        >
          <SelectTrigger id={`${uid}-protocol`}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {WIRE_OPTIONS.map((wire) => (
              <SelectItem key={wire.value} value={wire.value}>{wire.label}</SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>

      <div className="space-y-1">
        <Label htmlFor={`${uid}-url`} className="text-xs">接口地址（base_url）</Label>
        <Input
          id={`${uid}-url`}
          value={provider.base_url ?? ''}
          placeholder="https://api.deepseek.com"
          onChange={(e) => onChange({ base_url: e.target.value })}
        />
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <Label htmlFor={`${uid}-key`} className="text-xs">API key</Label>
          <Input
            id={`${uid}-key`}
            value={provider.api_key ?? ''}
            placeholder="未设置"
            onChange={(e) => onChange({ api_key: e.target.value })}
            className="font-mono text-xs"
          />
          <p className="text-xs text-muted-foreground">
            *** 开头 = 已保存（未修改）；清空 = 改用环境变量
          </p>
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${uid}-env`} className="text-xs">环境变量名（可选）</Label>
          <Input
            id={`${uid}-env`}
            value={provider.env_key ?? ''}
            placeholder="DEEPSEEK_API_KEY"
            onChange={(e) => onChange({ env_key: e.target.value })}
            className="font-mono text-xs"
          />
        </div>
      </div>

      {/* 模型列表 */}
      <div className="space-y-2">
        <div className="flex items-center justify-between">
          <Label className="text-xs">模型列表</Label>
          <div className="flex items-center gap-1">
            <IconButton
              aria-label="添加模型"
              title="添加模型"
              onClick={() => onModels([...rows, { id: '', vision: false }])}
            >
              <Plus aria-hidden="true" />
            </IconButton>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              onClick={() => void handleFetch()}
              disabled={fetching || !provider.id || !provider.base_url}
              className="text-muted-foreground"
            >
              {fetching
                ? <Loader2 className="h-3.5 w-3.5 animate-spin" />
                : <CloudDownload className="h-3.5 w-3.5" />}
              从服务商拉取
            </Button>
          </div>
        </div>
        {fetchMsg !== null && (
          <p
            role={fetchMsg.ok ? 'status' : 'alert'}
            className={`text-xs ${fetchMsg.ok ? 'text-muted-foreground' : 'text-danger'}`}
          >
            {fetchMsg.text}
          </p>
        )}
        {rows.map((row, i) => (
          <div key={i} className="flex items-center gap-2">
            <Input
              value={row.id}
              aria-label="模型名"
              placeholder="模型名，如 deepseek-v4-flash"
              onChange={(e) =>
                onModels(rows.map((r, j) => (j === i ? { ...r, id: e.target.value } : r)))
              }
              className="font-mono text-xs"
            />
            <span className="flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
              <Switch
                aria-label="支持视觉"
                checked={row.vision}
                onCheckedChange={(v) =>
                  onModels(rows.map((r, j) => (j === i ? { ...r, vision: v } : r)))
                }
              />
              视觉
            </span>
            <Input
              value={row.ctx ?? ''}
              type="number"
              min={1}
              step={1}
              placeholder="上下文窗口"
              title="上下文窗口 token 数；留空用默认"
              onChange={(e) => {
                const value = e.target.value
                const ctx = value === '' ? undefined : Number(value)
                if (ctx !== undefined && !Number.isFinite(ctx)) return
                onModels(rows.map((r, j) => (j === i ? { ...r, ctx } : r)))
              }}
              className="w-24 font-mono text-xs"
            />
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              onClick={() => onModels(rows.filter((_, j) => j !== i))}
              title="删除模型"
              aria-label="删除模型"
              className="shrink-0 text-muted-foreground hover:text-danger"
            >
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </div>
        ))}
      </div>
    </div>
  )
}
