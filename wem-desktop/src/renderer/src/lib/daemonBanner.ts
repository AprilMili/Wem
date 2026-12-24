/**
 * daemon 状态 → 界面上那条提示条的内容。
 *
 * 只有连不上（启动失败、协议版本不符）才占一条：就绪、启动中、停止这些都是正常的中间态，
 * 画面不该常驻一条状态灯。文案把「发生了什么、去哪儿看、下一步做什么」一次说完。
 */

import { describeProtocolVersion, type DaemonStatus } from '../../../shared/daemonStatus.ts'

export interface DaemonBanner {
  kind: 'failed' | 'version_mismatch'
  title: string
  /** 原因或两个版本号的对照 */
  detail: string
  /** 启动失败时的 sidecar 日志路径；版本不符时没有 */
  logPath: string | null
  /** 重试按钮上写什么 */
  retryLabel: string
}

export function daemonBanner(status: DaemonStatus | null): DaemonBanner | null {
  if (status === null) return null
  if (status.kind === 'failed') {
    return {
      kind: 'failed',
      title: 'daemon 没有启动起来',
      detail: status.reason,
      logPath: status.logPath,
      retryLabel: '重试启动',
    }
  }
  if (status.kind === 'version_mismatch') {
    return {
      kind: 'version_mismatch',
      title: 'daemon 协议版本不匹配',
      detail: `daemon 的协议版本是 ${describeProtocolVersion(status.runningProtocol)}，本程序需要 ${describeProtocolVersion(status.expectedProtocol)}。先重启那个 daemon（退出托盘或终端里的 wem），再点重试。`,
      logPath: null,
      retryLabel: '重新探测',
    }
  }
  return null
}