/**
 * daemon 端口：主进程与 vite 配置共用的唯一来源
 *
 * 端口不是本程序的自由选择，它是机器约定，归 wem-rs 的 wem-layout（src/port.rs）所有：
 * - 两个数是生成的：DEFAULT_PORT = 6809（生产口径，对外文档不变）与 DEV_PORT_OFFSET，
 *   由 wem-layout 的 gen-layout-ts 落成 layoutConstants.ts，这里 import 而不是手抄；
 * - 开发构建在默认端口上偏移一档 → 6810。开发机上 dev daemon 和正式安装的 prod
 *   daemon 常常同时在跑，错开端口让它们互不误连；
 * - env.rs 的 resolve_port()：WEM_PORT 覆盖一切。
 *
 * 还留在本文件里的只有「开发还是生产」这条判据——它按本程序拉起的那个构建算，
 * 规则与 wem-layout 的 is_dev() 相同（WEM_ENV 显式指定优先，否则看编译类型：
 * debug 编译算开发，release 算生产）。
 *
 * 「开发还是生产」由调用方给：本程序拉起哪个可执行文件就是哪种构建——开发版跑
 * wem-rs/target/debug（debug 构建 = Rust 侧的开发模式），打包版跑 resources 里的
 * release 构建。WEM_ENV 显式指定时以它为准，因为拉起的 daemon 子进程继承环境
 * 变量、它自己也按 WEM_ENV 判模式。
 */

import { DEFAULT_PORT, DEV_PORT_OFFSET } from '../renderer/src/api/generated/layoutConstants.ts'

/** daemon 端口：WEM_PORT > WEM_ENV（dev/prod）> 本程序拉起的构建 */
export function resolveDaemonPort(isDevBuild: boolean): number {
  // WEM_PORT 覆盖一切（与 Rust 侧 resolve_port 同规则；解析不出数字就当没设）
  const override = Number.parseInt(process.env['WEM_PORT'] ?? '', 10)
  if (Number.isInteger(override) && override > 0 && override < 65536) return override
  const env = process.env['WEM_ENV']
  const isDev = env === 'dev' ? true : env === 'prod' ? false : isDevBuild
  return DEFAULT_PORT + (isDev ? DEV_PORT_OFFSET : 0)
}