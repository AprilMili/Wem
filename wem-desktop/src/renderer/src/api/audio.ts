/**
 * audio API — 语音识别（ASR）配置的封装
 *
 * 读 audio.config.* 与 audio.status RPC（与 agent.config.* 同一表单语义：api_key 打码
 * 外泄、写回打码值由 daemon 还原）。
 */
import { rpcMethods } from './generated/rpcMethods'
import { wsClient } from './wsClient'

// ─── 配置（wem.json 的 audio 段）───────────────────────────────

export interface AudioProviderConfig {
  id: string
  name?: string
  wire: 'openai' | 'local'
  base_url: string
  api_key?: string | null
  env_key?: string | null
  model: string
}

export interface AudioSettingsForm {
  default?: string | null
  providers: AudioProviderConfig[]
}

export async function readAudioSettings(): Promise<AudioSettingsForm> {
  const r = await wsClient.rpc<{ audio: Partial<AudioSettingsForm> | null }>(rpcMethods.audio_config_read, {})
  // 归一化：wem.json 不存在或缺 audio 段时服务端返回 {}，直接用会拿到
  // undefined 的 providers（渲染 map 崩）
  const audio = r.audio ?? {}
  return {
    default: audio.default ?? null,
    providers: (Array.isArray(audio.providers) ? audio.providers : []).map((p) => ({
      ...p,
      wire: p.wire ?? 'openai',
      base_url: p.base_url ?? '',
      model: p.model ?? '',
    })),
  }
}

export async function writeAudioSettings(form: AudioSettingsForm): Promise<void> {
  await wsClient.rpc(rpcMethods.audio_config_write, { audio: form })
}

// ─── 状态 ─────────────────────────────────────────────────────

export interface AudioStatus {
  /** 当前生效后端（null = 未配置任何 provider） */
  active: { id: string; wire: 'openai' | 'local' } | null
  /** 本地模型文件是否就绪（只查文件不加载） */
  local_ready: boolean
  /** 本地模型目录名 */
  local_model: string
}

export async function getAudioStatus(): Promise<AudioStatus> {
  return wsClient.rpc<AudioStatus>(rpcMethods.audio_status, {})
}
