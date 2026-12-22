/**
 * Settings API — 用户设置持久化（WS RPC settings.get/set）
 *
 * 后端将 settings.json 存在数据目录（数据库同级），不关心 schema（前端校验）。
 */

import { rpcMethods } from './generated/rpcMethods'
import { wsClient } from './wsClient'

export async function getSettings(): Promise<Record<string, unknown>> {
  return wsClient.rpc<Record<string, unknown>>(rpcMethods.settings_get)
}

export async function saveSettings(settings: object): Promise<void> {
  await wsClient.rpc(rpcMethods.settings_set, { settings })
}
