/**
 * daemon 状态：主进程推送 + 初次拉取
 *
 * 界面上没有常驻的状态灯；留着这份快照是为了把「WS 未连接」这类错误翻成带原因与
 * 日志路径的句子（describeConnectionFailure），失败不至于只剩一句「连不上」。
 * 订阅在模块加载时建一次，跟模块一样长；拿不到桥（纯浏览器调试）就是没有状态。
 */

import { describeProtocolVersion, type DaemonStatus } from '../../../shared/daemonStatus'
import { wemBridge } from './wemBridge'

let snapshot: DaemonStatus | null = null

function publish(status: DaemonStatus): void {
  snapshot = status
}

const bridge = wemBridge()
if (bridge !== null) {
  void bridge.daemon
    .status()
    .then(publish)
    .catch((error: unknown) => {
      console.warn('[daemon] 取状态失败：', error)
    })
  bridge.daemon.onStatus(publish)
}

/** 一句能当错误提示用的详情：带原因与日志路径，不让用户去翻控制台 */
export function daemonStatusDetail(status: DaemonStatus | null = snapshot): string {
  if (status === null) return 'daemon 状态未知'
  switch (status.kind) {
    case 'ready':
      return `daemon 就绪（端口 ${status.port}）`
    case 'connecting':
      return '正在探活 daemon'
    case 'starting':
      return '正在启动 daemon（首次要编译，可能要十几秒）'
    case 'version_mismatch':
      return `daemon 的协议版本是 ${describeProtocolVersion(status.runningProtocol)}，本程序是 ${describeProtocolVersion(status.expectedProtocol)}，请重启 daemon`
    case 'failed':
      return `启动失败：${status.reason}。日志：${status.logPath}`
    case 'stopped':
      return 'daemon 已停止'
  }
}

/** 连接类失败的原始措辞（来自 WsClient / rpc） */
const CONNECTION_ERRORS = ['WS 未连接', '等待重连超时', 'daemon 还没就绪']

/**
 * 把「WS 未连接」这类对用户无意义的错误翻成带状态与出路的句子。
 * 不是连接问题就原样交回（别把真错误盖掉）。
 */
export function describeConnectionFailure(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error)
  if (!CONNECTION_ERRORS.some((marker) => message.includes(marker))) return message
  return `daemon 未连接（${daemonStatusDetail()}）`
}
