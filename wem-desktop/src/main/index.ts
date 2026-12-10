/**
 * Electron 主进程
 *
 * 职责（保持薄）：daemon 托管、窗口、白名单 IPC。业务逻辑全在 renderer，
 * 直连 daemon 的 HTTP/WS，不经这里中转。
 *
 * daemon 托管交给 DaemonSupervisor（supervisor/）：先探活复用已经在跑的那个，
 * 没有才拉起 sidecar；版本不符只把结论交给界面——绝不另起一个，也不收走
 * 别人（TUI 起的）那一个。
 */

import { app, BrowserWindow, session } from 'electron'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { initConsoleEncoding, writeConsole } from './consoleEncoding'
import { resolveDaemonPort } from './daemonPort'
import { daemonDiscoveryFile, daemonSidecarLog, repoRoot } from './daemonPaths'
import { registerIpc } from './ipc'
import { DaemonSupervisor } from './supervisor'
import type { SidecarSpec } from './supervisor/process'
import { IPC_CHANNELS } from '../shared/ipcChannels'

const __dirname = path.dirname(fileURLToPath(import.meta.url))

// electron-vite dev 注入的 renderer dev server URL；prod 为空 → loadFile
const RENDERER_URL = process.env['ELECTRON_RENDERER_URL']
const DAEMON_HOST = '127.0.0.1'
/**
 * daemon 端口：协议常量，取值规则镜像在 daemonPort.ts。
 * 判断开发/生产用 app.isPackaged——与 resolveBackendBinary 同一个判断：开发版
 * 拉 target/debug 的 debug 构建（Rust 侧 is_dev 为真，协议端口偏移一档到 6810），
 * 打包版拉 resources 里的 release 构建（生产端口 6809）。两端必须同源，否则
 * 开发机上桌面端连 6809、TUI 连 6810，会各自拉起一个 daemon、各写一份数据库。
 */
const DAEMON_PORT = resolveDaemonPort(!app.isPackaged)
// electron.vite.config 构建期注入的 git 版本（与 daemon 的 GIT_VERSION 同源）
declare const __WEM_GIT_VERSION__: string

let mainWindow: BrowserWindow | null = null

const supervisor = new DaemonSupervisor({
  expectedVersion: __WEM_GIT_VERSION__,
  // 发现文件：daemon 侧目前还不写它，读不到就当没有，退回按协议端口探活
  discoveryFile: daemonDiscoveryFile(),
  port: DAEMON_PORT,
  sidecar: sidecarSpec(),
  logFile: daemonSidecarLog(),
})

/**
 * 生产窗口用 loadFile 加载，WebSocket 的浏览器 Origin 是本地文件来源
 * （file://，Chromium 也可能表示为 null）；daemon 两者都不信任，只收结构化解析
 * 后的回环 http(s) 来源（connection.rs 的 origin_allowed）。这里把本应用发往
 * 回环 daemon 的握手 Origin 规范成那条连接自己的 HTTP 来源，仍由 daemon 执行
 * 同一套校验——端口因此不必再被烘进主进程。
 */
function configureRendererTransport(): void {
  session.defaultSession.webRequest.onBeforeSendHeaders(
    { urls: ['ws://127.0.0.1:*/*'], types: ['webSocket'] },
    (details, callback) => {
      const requestHeaders = { ...details.requestHeaders }
      for (const name of Object.keys(requestHeaders)) {
        if (name.toLowerCase() === 'origin') delete requestHeaders[name]
      }
      requestHeaders.Origin = `http://${new URL(details.url).host}`
      callback({ requestHeaders })
    },
  )
}

// ─── daemon 托管 ────────────────────────────────────────────

/** daemon 的可执行文件与参数（单二进制 wem 的 daemon 子命令）：
 *  - 打包后的正式版：安装目录里的 resources/backend
 *  - 开发模式：wem-rs/target/debug（改完 Rust 代码 cargo build 就更新这里）
 *  - 设了 WEM_DAEMON_BIN 环境变量就用指定的路径
 *  启动目录统一设为仓库根：daemon 找 wem.json 时优先看当前目录，
 *  这样开发模式下它能读到仓库根的 wem.json。 */
function sidecarSpec(): SidecarSpec {
  const binaryName = process.platform === 'win32' ? 'wem.exe' : 'wem'
  const args = ['daemon', '--host', DAEMON_HOST, '--port', String(DAEMON_PORT)]
  if (app.isPackaged) {
    const binary = path.join(process.resourcesPath, 'backend', binaryName)
    return { command: binary, args, cwd: path.dirname(binary) }
  }
  const root = repoRoot()
  const command =
    process.env['WEM_DAEMON_BIN'] ?? path.resolve(root, 'wem-rs/target/debug', binaryName)
  return { command, args, cwd: root, missingHint: '请先 cargo build -p wem 编出 daemon' }
}

// ─── 窗口 ───────────────────────────────────────────────────

function createWindow(): void {
  mainWindow = new BrowserWindow({
    width: 1280,
    height: 832,
    minWidth: 800,
    minHeight: 600,
    titleBarStyle: 'hiddenInset',
    backgroundColor: '#ffffff',
    show: false,
    webPreferences: {
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: false, // ESM preload 需要（contextIsolation 仍隔离）
      preload: path.join(__dirname, '../preload/index.mjs'),
    },
  })

  mainWindow.on('ready-to-show', () => mainWindow?.show())
  mainWindow.on('closed', () => {
    mainWindow = null
  })
  mainWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  if (!RENDERER_URL) {
    // 生产 renderer 始终是本地构建产物；禁止页面跳到远端后复用同一窗口。
    mainWindow.webContents.on('will-navigate', (event) => event.preventDefault())
  }

  if (RENDERER_URL) {
    mainWindow.loadURL(RENDERER_URL)
  } else {
    mainWindow.loadFile(path.join(__dirname, '../renderer/index.html'))
  }
}

// ─── 生命周期 ───────────────────────────────────────────────

app.whenReady().then(async () => {
  // 控制台编码检测先于一切 [backend] 输出（GBK 终端中文转码依赖它）
  await initConsoleEncoding()
  // 麦克风权限：无 handler 时 Electron 默认拒绝 getUserMedia（语音输入
  // 静默失败）。本地单用户应用，媒体权限直接放行，其余保守拒绝
  session.defaultSession.setPermissionRequestHandler((_wc, permission, callback) => {
    callback(permission === 'media')
  })
  configureRendererTransport()
  registerIpc(supervisor)
  supervisor.onStatus((status) => {
    // 控制台播报只此一处：状态变化写一行，失败与版本不符带上原因
    const detail =
      status.kind === 'ready'
        ? `：端口 ${status.port}，版本 ${status.version}，本次${status.owned ? '由桌面端拉起' : '复用已有的 daemon'}`
        : status.kind === 'failed'
          ? `：${status.reason}（日志 ${status.logPath}）`
          : status.kind === 'version_mismatch'
            ? `：运行中的 daemon 是 ${status.running}，本程序是 ${status.expected}——请重启它`
            : ''
    writeConsole(
      `[backend] daemon ${status.kind}${detail}\n`,
      status.kind === 'failed' || status.kind === 'version_mismatch',
    )
    if (mainWindow !== null && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send(IPC_CHANNELS.daemonOnStatus, status)
    }
  })
  // 先出窗口再管 daemon：M1 要求 3 秒内出窗口，内核慢慢起不该让人对着白屏等
  createWindow()
  // 结果与失败原因都由上面那个 onStatus 订阅播报，这里只负责发令
  void supervisor.ensureStarted().catch((error: unknown) => {
    writeConsole(`[backend] 拉起流程异常：${String(error)}\n`, true)
  })

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow()
  })
})

app.on('window-all-closed', () => {
  // 托盘常驻在下一步接；现在关窗即退出，自己拉起的 daemon 一起收走。
  // 不等它退完：SIGTERM 已经发出，daemon 自己落定后台任务，退出流程不能挂住
  void supervisor.stop()
  if (process.platform !== 'darwin') app.quit()
})

app.on('before-quit', () => {
  void supervisor.stop()
})
