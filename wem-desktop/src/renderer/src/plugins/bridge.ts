/**
 * 插件宿主与主进程的接线口
 *
 * 插件要走主进程的三件事——manifest 扫描、入口代码读取、storage 与数据目录——
 * 原本走 preload 的 plugins:* 通道。M1 的 preload 白名单只留契约里的十项
 * （docs/06-clients/desktop/02-implementation.md），插件能力要等 M3 的插件宿主
 * 重新决定走 daemon RPC 还是独立宿主进程，这里把每一处调用变成明确的失败，
 * 不让插件功能静默失效。
 */

export function pluginBridgeUnavailable(what: string): never {
  throw new Error(`插件能力未接线：${what} 要等 M3 的插件宿主（preload 白名单只有十项）`)
}