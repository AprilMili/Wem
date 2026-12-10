/**
 * 退出流程
 *
 * 「从托盘退出」的顺序是固定的，塞进事件回调里就没法验了：
 *   1. 自己拉起的 daemon：先让会话收尾、等后台任务落定（上限 30 秒）；
 *   2. 收走那个 daemon（只有 owned 的才收）；
 *   3. 退出应用。
 * 别人的 daemon（TUI 起的、正在跑长任务的）一根手指都不碰：我们的连接随应用退出
 * 自然断开，它继续干活——收它会打断用户在别处的工作。
 *
 * 依赖全从参数进来，两条路径都能用假的走一遍。
 */

/**
 * 等后台任务落定的上限。30 秒够一次工具调用收尾；再久用户会以为应用卡死，
 * 超时要留下痕迹再收走，不静默杀。
 */
export const SETTLE_TIMEOUT_MS = 30_000

export interface ShutdownOptions {
  /** 当前 daemon 是不是自己拉起的 */
  isDaemonOwned(): boolean
  /** 让会话收尾并等后台任务落定；true = 已落定，false = 到上限还没完 */
  waitForSessionsToSettle(timeoutMs: number): Promise<boolean>
  /** 收走自己拉起的 daemon（非 owned 时不会走到这里） */
  stopDaemon(): Promise<void>
  /** 告警落点：终端与日志，不许吞 */
  warn(message: string): void
  /** 真正退出 */
  quit(): void
}

export async function shutdownForExit(options: ShutdownOptions): Promise<void> {
  if (options.isDaemonOwned()) {
    try {
      const settled = await options.waitForSessionsToSettle(SETTLE_TIMEOUT_MS)
      if (!settled) {
        options.warn(
          `后台任务 ${SETTLE_TIMEOUT_MS / 1000} 秒内没有落定：收走 daemon，进行中的任务会被中断`,
        )
      }
    } catch (error) {
      // 等不出结论也要留痕，然后按强制收走处理（不能因为查询失败就永远不退）
      options.warn(`等待后台任务落定时出错：${describeError(error)}`)
    }
    try {
      await options.stopDaemon()
    } catch (error) {
      options.warn(`收走 daemon 失败：${describeError(error)}`)
    }
  }
  options.quit()
}

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}