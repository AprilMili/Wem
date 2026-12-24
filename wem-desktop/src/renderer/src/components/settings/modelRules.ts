/**
 * 模型配置表单的校验与候选（纯函数，不碰 React；node --test 直接跑）
 *
 * 只拦「不用问后端就知道不对」的：默认模型选择串的形状、最大 token、provider 标识；
 * 其余交给 daemon 落盘前校验，错误原样显示。
 */

export interface ModelEndpointShape {
  id: string
  models?: Array<string | { id: string }>
}

export interface ModelFormShape {
  model?: string
  max_tokens?: number
  endpoints: ModelEndpointShape[]
}

/** 不合法给一句人话；合法是 null */
export function validateModelForm(form: ModelFormShape): string | null {
  const model = (form.model ?? '').trim()
  if (model === '') return '先选一个默认模型'
  const slash = model.indexOf('/')
  if (slash <= 0 || slash === model.length - 1) {
    return '模型要写成 "<端点或路由>/<模型>"（例：openai/gpt-4o 或 auto/gpt-4o）'
  }
  if (form.max_tokens !== undefined && (!Number.isInteger(form.max_tokens) || form.max_tokens < 1)) {
    return '单次回复最大 token 要写正整数'
  }
  const ids = form.endpoints.map((endpoint) => endpoint.id.trim())
  if (ids.some((id) => id === '')) return '每个服务商都要有标识（id）'
  const seen = new Set<string>()
  for (const id of ids) {
    if (seen.has(id)) return `服务商标识重复：${id}`
    seen.add(id)
  }
  return null
}

/** 下拉候选：`<服务商 id>/<模型>`；当前值不在候选里也要列进去，否则选择框显示成空白 */
export function modelChoices(endpoints: ModelEndpointShape[], current: string | undefined): string[] {
  const list = endpoints
    .filter((endpoint) => endpoint.id.trim() !== '')
    .flatMap((endpoint) =>
      (endpoint.models ?? []).map((model) => `${endpoint.id}/${typeof model === 'string' ? model : model.id}`),
    )
  const trimmed = (current ?? '').trim()
  return trimmed !== '' && !list.includes(trimmed) ? [trimmed, ...list] : list
}