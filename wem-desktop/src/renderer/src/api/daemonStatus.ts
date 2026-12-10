/**
 * daemon 状态：主进程推送 + 初次拉取
 *
 * 顶栏、底栏、托盘菜单都要看它，所以订阅只建一次，组件用 useSyncExternalStore 读。
 */

import { useSyncExternalStore } from 'react'
import type { DaemonStatus } from '../../../shared/daemonStatus'
import { wemBridge } from './wemBridge'

let snapshot: DaemonStatus | null = null
const listeners = new Set<() => void>()

function publish(status: DaemonStatus): void {
  snapshot = status
  for (const listener of listeners) listener()
}

let wired = false

function wire(): void {
  if (wired) return
  wired = true
  const bridge = wemBridge()
  if (bridge === null) return
  void bridge.daemon
    .status()
    .then(publish)
    .catch((error: unknown) => {
      console.warn('[daemon] 取状态失败：', error)
    })
  bridge.daemon.onStatus(publish)
}

function subscribe(listener: () => void): () => void {
  wire()
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function useDaemonStatus(): DaemonStatus | null {
  return useSyncExternalStore(subscribe, () => snapshot, () => null)
}

/** 一句话状态（顶栏、底栏、托盘提示共用同一套措辞） */
export function daemonStatusLabel(status: DaemonStatus | null): string {
  if (status === null) return '连接中…'
  switch (status.kind) {
    case 'ready':
      return `daemon 就绪 · ${status.port}${status.owned ? '' : '（复用）'}`
    case 'connecting':
      return '正在探活…'
    case 'starting':
      return '正在拉起 daemon…'
    case 'version_mismatch':
      return `版本不符（运行中 ${status.running}）`
    case 'failed':
      return `daemon 起不来`
    case 'stopped':
      return 'daemon 已停止'
  }
}

/** 需要用户处理的失败态：界面用醒目的颜色 */
export function isDaemonProblem(status: DaemonStatus | null): boolean {
  return status?.kind === 'failed' || status?.kind === 'version_mismatch'
}
