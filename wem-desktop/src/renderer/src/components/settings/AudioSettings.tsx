/**
 * AudioSettings — 语音识别（ASR）配置表单
 *
 * provider 列表（增删改 + 默认切换）+ 保存。保存是合并语义：只写
 * audio.providers / audio.default，wem.json 其余内容原样保留，
 * 保存即生效（daemon 同步刷新内存快照）。
 *
 * API key 显示打码值（***尾4）：不改原样传回由 daemon 还原；清空 =
 * 删除；输入新值 = 覆盖（与 ModelSettings 同一约定）。
 *
 * 本地模型（出厂默认兜底）是 ASR 本地专项，此处只留说明占位。
 */

import { useCallback, useEffect, useId, useState } from 'react'
import { Plus, Trash2, Save, Loader2, Mic } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { IconButton } from '@/components/ui/icon-button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import {
  readAudioSettings, writeAudioSettings, getAudioStatus,
  type AudioSettingsForm, type AudioProviderConfig, type AudioStatus,
} from '@/api/audio'
import { effectiveAudioDefault, validateAudioForm } from './audioRules'
import { SettingsPanelHeader } from './SettingsPanelHeader'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

const WIRE_OPTIONS: Array<{ value: AudioProviderConfig['wire']; label: string }> = [
  { value: 'openai', label: 'OpenAI 兼容（/audio/transcriptions）' },
  { value: 'local', label: '本地推理（SenseVoice，离线免费）' },
]
const WIRE_ITEMS = WIRE_OPTIONS.map((option) => ({ value: option.value, label: option.label }))

interface Feedback { ok: boolean; text: string }

export function AudioSettings() {
  const [form, setForm] = useState<AudioSettingsForm>({ providers: [] })
  const [baseline, setBaseline] = useState<string | null>(null)
  const [status, setStatus] = useState<AudioStatus | null>(null)
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [message, setMessage] = useState<Feedback | null>(null)

  const load = useCallback(async (silent = false): Promise<void> => {
    if (!silent) setLoading(true)
    try {
      const [nextForm, nextStatus] = await Promise.all([readAudioSettings(), getAudioStatus()])
      setForm(nextForm)
      setBaseline(JSON.stringify(nextForm))
      setStatus(nextStatus)
    } catch (e) {
      setMessage({ ok: false, text: `读取失败：${describe(e)}` })
    } finally {
      if (!silent) setLoading(false)
    }
  }, [])

  useEffect(() => { void load() }, [load])

  const editForm = (updater: (previous: AudioSettingsForm) => AudioSettingsForm): void => {
    setForm(updater)
    setMessage(null)
  }

  const patchProvider = (idx: number, patch: Partial<AudioProviderConfig>): void => {
    editForm((f) => {
      const previous = f.providers[idx]
      const providers = f.providers.map((p, i) => (i === idx ? { ...p, ...patch } : p))
      // 改默认那个的 ID 时把默认引用一起改过去，不然默认会悄悄落回第一个
      const nextDefault =
        previous !== undefined && f.default === previous.id && patch.id !== undefined
          ? patch.id
          : f.default
      return { ...f, providers, default: nextDefault }
    })
  }

  const addProvider = (): void => {
    editForm((f) => ({
      ...f,
      providers: [
        ...f.providers,
        { id: '', wire: 'openai', base_url: '', model: 'whisper-1' },
      ],
    }))
  }

  const removeProvider = (idx: number): void => {
    editForm((f) => {
      const removed = f.providers[idx]
      const providers = f.providers.filter((_, i) => i !== idx)
      const next: AudioSettingsForm = { ...f, providers }
      if (f.default === removed?.id) next.default = providers[0]?.id ?? null
      return next
    })
  }

  const setDefault = (id: string): void => {
    editForm((f) => ({ ...f, default: id }))
  }

  const handleSave = async (): Promise<void> => {
    const invalid = validateAudioForm(form)
    if (invalid !== null) {
      setMessage({ ok: false, text: invalid })
      return
    }
    setSaving(true)
    setMessage(null)
    try {
      await writeAudioSettings(form)
      setMessage({ ok: true, text: '已保存并生效' })
      await load(true)
    } catch (e) {
      setMessage({ ok: false, text: `保存失败：${describe(e)}` })
    } finally {
      setSaving(false)
    }
  }

  const dirty = baseline !== null && JSON.stringify(form) !== baseline
  const defaultId = effectiveAudioDefault(form)

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <SettingsPanelHeader title="语音">
        {!loading && (
          <>
            <Button type="button" variant="ghost" size="xs" className="text-muted-foreground" onClick={addProvider}>
              <Plus /> 添加 API 服务
            </Button>
            {dirty && !saving && <span className="text-xs text-muted-foreground">有未保存的修改</span>}
            <Button onClick={() => void handleSave()} disabled={saving} size="sm" className="gap-2">
              {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
              保存
            </Button>
          </>
        )}
      </SettingsPanelHeader>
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
        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto pr-1 pb-1">
          {/* 本地模型（出厂默认兜底；状态来自 audio.status，只查文件不加载） */}
          <div className="flex gap-3 rounded-md bg-muted/30 p-3">
        <Mic className="mt-0.5 h-4 w-4 shrink-0 text-muted-foreground" />
        <div className="min-w-0 space-y-1 text-sm">
          <p className="flex items-center gap-2 font-medium text-foreground">
            本地语音识别
            <span className={`text-xs font-normal ${status?.local_ready ? 'text-foreground' : 'text-muted-foreground'}`}>
              {status?.local_ready ? '已就绪' : '未就绪'}
            </span>
          </p>
          {status === null ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              读不到 daemon 的语音状态（连接断开或 daemon 还没就绪）；稍后重新打开设置看。
            </p>
          ) : status.local_ready ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              模型 {status.local_model}（离线、免费）。未指定默认时本地兜底，当前生效后端：
              {status.active ? ` ${status.active.id}（${status.active.wire === 'local' ? '本地' : 'API'}）` : ' 未配置'}。
            </p>
          ) : (
            <p className="text-xs leading-relaxed text-muted-foreground">
              下载 sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17（ModelScope 可下，取
              model.int8.onnx 与 tokens.txt）放到 ~/.wem/models/asr/{status.local_model}/，
              并将 silero_vad.onnx 放到 ~/.wem/models/asr/vad/。就绪后未指定默认时本地兜底，离线可用。
            </p>
          )}
        </div>
      </div>

          {form.providers.map((p, idx) => (
            <AudioProviderCard
              key={idx}
              provider={p}
              isDefault={p.id.trim() !== '' && p.id === defaultId}
              onChange={(patch) => patchProvider(idx, patch)}
              onSetDefault={() => setDefault(p.id)}
              onRemove={() => removeProvider(idx)}
            />
          ))}
        </div>
      )}
    </div>
  )
}

// ─── 服务卡片 ─────────────────────────────────────────────────

function AudioProviderCard({
  provider, isDefault, onChange, onSetDefault, onRemove,
}: {
  provider: AudioProviderConfig
  isDefault: boolean
  onChange: (patch: Partial<AudioProviderConfig>) => void
  onSetDefault: () => void
  onRemove: () => void
}) {
  const uid = useId()
  const canDefault = provider.id.trim() !== ''

  return (
    <div className="space-y-3 rounded-md bg-muted/30 p-3">
      <div className="flex items-center justify-between gap-2">
        <p className="min-w-0 truncate text-xs font-medium text-foreground">
          {provider.id.trim() || '（未填 ID）'}
        </p>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            type="button"
            variant={isDefault ? 'secondary' : 'ghost'}
            size="xs"
            onClick={onSetDefault}
            disabled={!canDefault}
            aria-pressed={isDefault}
            title={canDefault ? '作为默认语音服务' : '先填 ID 才能设为默认'}
          >
            {isDefault ? '默认' : '设为默认'}
          </Button>
          <IconButton
            aria-label="删除这个语音服务"
            title="删除这个语音服务"
            onClick={onRemove}
            className="hover:text-danger"
          >
            <Trash2 aria-hidden="true" />
          </IconButton>
        </div>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <Label htmlFor={`${uid}-id`} className="text-xs">ID</Label>
          <Input
            id={`${uid}-id`}
            value={provider.id}
            onChange={(e) => onChange({ id: e.target.value })}
            placeholder="如 siliconflow"
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${uid}-wire`} className="text-xs">协议</Label>
          <Select
            items={WIRE_ITEMS}
            value={provider.wire}
            onValueChange={(value) =>
              onChange({ wire: (value ?? 'openai') as AudioProviderConfig['wire'] })
            }
          >
            <SelectTrigger id={`${uid}-wire`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {WIRE_OPTIONS.map((option) => (
                <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      <div className="space-y-1">
        <Label htmlFor={`${uid}-url`} className="text-xs">服务地址</Label>
        <Input
          id={`${uid}-url`}
          value={provider.base_url}
          onChange={(e) => onChange({ base_url: e.target.value })}
          placeholder="https://api.siliconflow.cn/v1"
        />
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <Label htmlFor={`${uid}-key`} className="text-xs">API Key</Label>
          <Input
            id={`${uid}-key`}
            type="password"
            value={provider.api_key ?? ''}
            onChange={(e) => onChange({ api_key: e.target.value })}
            placeholder="留空改用环境变量"
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${uid}-model`} className="text-xs">模型</Label>
          <Input
            id={`${uid}-model`}
            value={provider.model}
            onChange={(e) => onChange({ model: e.target.value })}
            placeholder="FunAudioLLM/SenseVoiceSmall"
          />
        </div>
      </div>
    </div>
  )
}
