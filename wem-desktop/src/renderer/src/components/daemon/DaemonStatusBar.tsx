/**
 * DaemonStatusBar — daemon 启动失败或协议版本不符时，窗口底部那条提示条
 *
 * 主进程推 DaemonStatus（daemon.status / onStatus），只有连不上才占一条：原因、日志路径、
 * 重试按钮。重试调 daemon.restart()（重置崩溃预算、重新探活/拉起）；正常态不占任何高度。
 */

import { useEffect, useState } from 'react'
import { AlertTriangle } from 'lucide-react'
import { wemBridge } from '@/api/wemBridge'
import { Button } from '@/components/ui/button'
import { daemonBanner } from '@/lib/daemonBanner'
import type { DaemonStatus } from '../../../../shared/daemonStatus.ts'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function DaemonStatusBar() {
  const [status, setStatus] = useState<DaemonStatus | null>(null)
  const [retrying, setRetrying] = useState(false)
  const [retryError, setRetryError] = useState<string | null>(null)

  useEffect(() => {
    const bridge = wemBridge()
    if (bridge === null) return
    let alive = true
    const off = bridge.daemon.onStatus((next) => {
      if (alive) {
        setStatus(next)
        setRetryError(null)
      }
    })
    void bridge.daemon
      .status()
      .then((next) => {
        if (alive) setStatus(next)
      })
      .catch((cause: unknown) => console.warn('[daemon] 取状态失败：', cause))
    return () => {
      alive = false
      off()
    }
  }, [])

  const banner = daemonBanner(status)
  if (banner === null) return null

  const retry = async (): Promise<void> => {
    const bridge = wemBridge()
    if (bridge === null || retrying) return
    setRetrying(true)
    setRetryError(null)
    try {
      const next = await bridge.daemon.restart()
      setStatus(next)
    } catch (cause) {
      setRetryError(describe(cause))
    } finally {
      setRetrying(false)
    }
  }

  return (
    <div
      role="alert"
      data-testid="daemon-status-bar"
      className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 bg-danger/10 px-3 py-1.5 text-xs text-danger"
    >
      <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
      <span className="shrink-0 font-medium">{banner.title}</span>
      <span className="min-w-0 flex-1 truncate select-text" title={banner.detail}>
        {banner.detail}
        {retryError !== null && `（重试失败：${retryError}）`}
      </span>
      {banner.logPath !== null && (
        <span
          className="hidden max-w-72 shrink-0 truncate font-mono text-danger sm:inline"
          title={banner.logPath}
        >
          日志：<span className="select-text">{banner.logPath}</span>
        </span>
      )}
      <Button
        variant="outline"
        size="xs"
        className="shrink-0 text-foreground"
        disabled={retrying}
        onClick={() => void retry()}
      >
        {retrying ? '正在重试…' : banner.retryLabel}
      </Button>
    </div>
  )
}
