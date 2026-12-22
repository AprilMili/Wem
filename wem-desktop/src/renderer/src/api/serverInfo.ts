import type { ServerInfo } from './generated/ServerInfo'
import { rpcMethods } from './generated/rpcMethods'
import { wsClient } from './wsClient'

/** daemon 自报的构建标识（git 短哈希 + dirty）：报错时给人看，一眼分清跑的是不是旧进程 */
export function fetchServerInfo(): Promise<ServerInfo> {
  return wsClient.rpc<ServerInfo>(rpcMethods.server_info)
}