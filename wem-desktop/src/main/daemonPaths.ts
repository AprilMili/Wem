/**
 * daemon 数据根的路径镜像（wem-layout/src/paths.rs 的 TS 侧）
 *
 * TS 引不到 Rust 的函数，数据根规则只能手抄一份：WEM_DATA_ROOT 覆盖一切；
 * 否则开发构建用仓库根的 .wem_develop/，安装版用用户主目录下的 .wem/
 * （Rust 侧走 exe 往上找 .git，本仓库里等价于仓库根）。改 Rust 那一侧时要跟着
 * 改这里——与 daemonPort.ts 镜像端口规则同一个道理。
 *
 * 数据根里的文件名只在本文件出现：supervisor 落日志、找发现文件都从这里取，
 * 别处不许自己拼。仓库根也归这里——它是同一类事实（本机目录布局），而且有两个
 * 调用方（dev 的 sidecar 路径、cargo 的工作目录）。
 */

import { app } from 'electron'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))

/** 桌面端拉起的 sidecar 的 stdout/stderr 落点（daemon 自己的日志另有文件） */
const SIDECAR_LOG_NAME = 'desktop-daemon.log'

/** 桌面端自己的日志：退出告警、收走失败这类不来自子进程的事 */
const DESKTOP_LOG_NAME = 'desktop.log'

/** 发现文件：daemon 侧还没开始写它，读不到就当没有 */
const DISCOVERY_FILE_NAME = 'daemon.json'

/** 仓库根：锚定 main 脚本自身位置（out/main/index.js 向上三级）。只开发模式用 */
export function repoRoot(): string {
  return path.resolve(__dirname, '../../..')
}

/** 数据根：WEM_DATA_ROOT > WEM_ENV（dev/prod）> 本程序拉起的构建 */
export function daemonDataRoot(): string {
  const override = process.env['WEM_DATA_ROOT']
  if (override) return override
  const env = process.env['WEM_ENV']
  const isDev = env === 'dev' ? true : env === 'prod' ? false : !app.isPackaged
  return isDev ? path.join(repoRoot(), '.wem_develop') : path.join(os.homedir(), '.wem')
}

/** daemon 的日志目录（它自己也往这里写） */
export function daemonLogDir(): string {
  return path.join(daemonDataRoot(), 'logs')
}

/** sidecar 的日志文件：路径固定，失败时原样交给界面去打开 */
export function daemonSidecarLog(): string {
  return path.join(daemonLogDir(), SIDECAR_LOG_NAME)
}

/** 桌面端自己的日志文件（托盘的「打开日志目录」把两份日志一起暴露给用户） */
export function desktopLog(): string {
  return path.join(daemonLogDir(), DESKTOP_LOG_NAME)
}

/** 发现文件路径（内容格式待 daemon 侧落定，见 supervisor/discovery.ts） */
export function daemonDiscoveryFile(): string {
  return path.join(daemonDataRoot(), DISCOVERY_FILE_NAME)
}