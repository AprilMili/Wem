/**
 * 语音识别表单的校验与默认项推导（纯函数，node --test 直接跑）
 */

export interface AudioProviderShape {
  id: string
  wire: 'openai' | 'local'
  base_url: string
  model: string
}

export interface AudioFormShape {
  default?: string | null
  providers: AudioProviderShape[]
}

/** 当前默认用哪个：显式默认还在列表里就用它，否则退回第一个；没有服务就是 null */
export function effectiveAudioDefault(form: AudioFormShape): string | null {
  const ids = form.providers.map((provider) => provider.id).filter((id) => id.trim() !== '')
  if (form.default !== undefined && form.default !== null && ids.includes(form.default)) return form.default
  return ids[0] ?? null
}

export function validateAudioForm(form: AudioFormShape): string | null {
  const ids = form.providers.map((provider) => provider.id.trim())
  if (ids.some((id) => id === '')) return '每个语音服务的 ID 不能为空'
  const seen = new Set<string>()
  for (const id of ids) {
    if (seen.has(id)) return `语音服务 ID 重复：${id}`
    seen.add(id)
  }
  for (const provider of form.providers) {
    if (provider.wire === 'openai' && provider.base_url.trim() === '') {
      return `「${provider.id.trim()}」是 OpenAI 兼容协议，需要服务地址`
    }
    if (provider.wire === 'local' && provider.model.trim() === '') {
      return `「${provider.id.trim()}」是本地推理，需要模型目录名（如 sense-voice）`
    }
  }
  return null
}