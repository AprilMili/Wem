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

import { app, BrowserWindow, nativeTheme, Notification, session, shell } from 'electron'
import { appendFileSync, mkdirSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { initConsoleEncoding, writeConsole } from './consoleEncoding'
import { waitForDaemonIdle } from './daemonActivity'
import { resolveDaemonPort } from './daemonPort'
import { daemonDiscoveryFile, daemonLogDir, daemonSidecarLog, desktopLog, repoRoot } from './daemonPaths'
import { registerIpc } from './ipc'
import { readConfig } from './config'
import { createMenus } from './menu'
import { shutdownForExit } from './shutdown'
import { DaemonSupervisor } from './supervisor'
import type { SidecarSpec } from './supervisor/process'
import { TerminalManager } from './terminal'
import { windowBackground } from './theme'
import { createTray } from './tray'
import type { AppTray } from './tray'
import { TRAFFIC_LIGHT_POSITION, windowStateOf } from './windowState'
import { IPC_CHANNELS } from '../shared/ipcChannels'
import { describeProtocolVersion } from '../shared/daemonStatus'
import { normalizeThemeSetting } from '../shared/themeDocument'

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
// electron.vite.config 构建期注入的 git 版本（与 daemon 的 GIT_VERSION 同源）：只拿来做诊断比对，
// 兼容判定在 supervisor 里看协议版本，不看它
declare const __WEM_GIT_VERSION__: string

let mainWindow: BrowserWindow | null = null
let appTray: AppTray | null = null
/** 正在走退出流程：window 的 close 要放行，不能拦成「收进托盘」 */
let isQuitting = false
/** 首次关窗的提示只给一次 */
let trayHintShown = false

const supervisor = new DaemonSupervisor({
  // 发现文件：daemon 侧目前还不写它，读不到就当没有，退回按协议端口探活
  discoveryFile: daemonDiscoveryFile(),
  port: DAEMON_PORT,
  sidecar: sidecarSpec(),
  logFile: daemonSidecarLog(),
})

const menus = createMenus({ openLogDir: () => void shell.openPath(daemonLogDir()) })
const terminals = new TerminalManager()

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

/**
 * daemon 怎么起（单二进制 wem 的 daemon 子命令）：
 *  - 打包版：安装目录里的 resources/backend 可执行文件；
 *  - 开发期：走 `cargo run -p wem -- daemon …`，让 cargo 自己保证跑的是最新代码。
 *    target/debug 里那个 exe 只在 cargo build 时更新，而开发时常驻的是 cargo run /
 *    cargo test，exe 很容易是旧的；协议没变就照样能连，变了握手就 version_mismatch。
 *  - 设了 WEM_DAEMON_BIN 就用指定的可执行文件（调试别的构建时用）。
 *  开发期工作目录设为 wem-rs（cargo 要在这儿跑）；打包版设为 exe 旁边。
 */
function sidecarSpec(): SidecarSpec {
  const binaryName = process.platform === 'win32' ? 'wem.exe' : 'wem'
  const args = ['daemon', '--host', DAEMON_HOST, '--port', String(DAEMON_PORT)]
  if (app.isPackaged) {
    const binary = path.join(process.resourcesPath, 'backend', binaryName)
    return { command: binary, args, cwd: path.dirname(binary) }
  }
  const workspace = path.join(repoRoot(), 'wem-rs')
  const override = process.env['WEM_DAEMON_BIN']
  if (override) return { command: override, args, cwd: workspace }
  return {
    command: 'cargo',
    args: ['run', '-p', 'wem', '--', ...args],
    cwd: workspace,
    missingHint: 'daemon 未能启动，日志见数据根 logs/ 目录下的 desktop-daemon.log',
  }
}

// ─── 窗口 ───────────────────────────────────────────────────

/** 唤出窗口：最小化/隐藏的都恢复，没有窗口就重建 */
function showMainWindow(): void {
  if (mainWindow === null || mainWindow.isDestroyed()) {
    createWindow()
    return
  }
  if (mainWindow.isMinimized()) mainWindow.restore()
  mainWindow.show()
  mainWindow.focus()
  mainWindow.webContents.send(IPC_CHANNELS.windowOnTrayToggle)
}

/** 关窗 = 收进托盘（后台任务继续跑）；真正的退出只从托盘菜单走 */
function hideToTray(): void {
  mainWindow?.hide()
  notifyHiddenToTray()
}

/** 首次收进托盘时提示一次：窗口消失不是退出了 */
function notifyHiddenToTray(): void {
  if (trayHintShown) return
  trayHintShown = true
  if (!Notification.isSupported()) return
  new Notification({
    title: 'Wem 仍在后台运行',
    body: '点托盘图标可以重新打开；从托盘菜单退出会先让后台任务收尾。',
  }).show()
}

const isMac = process.platform === 'darwin'

function createWindow(): void {
  // 窗口底色按当前主题与模式算（不等渲染端）：深色模式重启时第一帧就不是白的
  const theme = normalizeThemeSetting(readConfig().theme)
  mainWindow = new BrowserWindow({
    width: 1280,
    height: 832,
    minWidth: 800,
    minHeight: 600,
    // 自绘标题栏：Windows / Linux 整个窗口无边框（圆角、阴影、贴边缩放都由系统给，不自己画）；
    // macOS 保留系统外框只藏标题栏，红绿灯按标题栏高度对齐（位置在 windowState 里定）
    ...(isMac
      ? { titleBarStyle: 'hiddenInset' as const, trafficLightPosition: TRAFFIC_LIGHT_POSITION }
      : { frame: false }),

    backgroundColor: windowBackground(theme, nativeTheme.shouldUseDarkColors),
    show: false,
    webPreferences: {
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: false, // ESM preload 需要（contextIsolation 仍隔离）
      preload: path.join(__dirname, '../preload/index.mjs'),
    },
  })

  // 标题栏的图标（最大化 ↔ 还原）与全屏时藏不藏，跟着这四个事件走
  const pushState = (): void => {
    if (mainWindow !== null && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send(IPC_CHANNELS.windowOnState, windowStateOf(mainWindow))
    }
  }
  mainWindow.on('maximize', pushState)
  mainWindow.on('unmaximize', pushState)
  mainWindow.on('enter-full-screen', pushState)
  mainWindow.on('leave-full-screen', pushState)

  // 标题栏是拖拽区，Windows / Linux 上右键落不到页面：系统菜单换成我们自己的窗口菜单。不传坐标，
  // 弹在鼠标处（事件给的 point 不是屏幕坐标，按文档换算反而落错地方）
  mainWindow.on('system-context-menu', (event) => {
    event.preventDefault()
    if (mainWindow === null || mainWindow.isDestroyed()) return
    void menus.popup(mainWindow, 'window')
  })
  // 没有应用菜单的平台，重载 / 开发者工具 / 全屏的快捷键由主进程自己接
  mainWindow.webContents.on('before-input-event', (event, input) => {
    if (mainWindow !== null && !mainWindow.isDestroyed()) menus.interceptShortcut(event, input, mainWindow)
  })
  // 输入框与可编辑区上的右键（Electron 默认什么都不弹）
  menus.attachEditableContextMenu(mainWindow)

  // 终端归窗口：整页重载换掉整份文档，旧页的终端全部收掉（did-start-navigation 带 isSameDocument，
  // 路由里的同文档变化不算）。HMR 只换模块不触发导航，残留的终端留到关窗时在 closed / before-quit 收
  const ownerId = mainWindow.webContents.id
  mainWindow.webContents.on('did-start-navigation', (details) => {
    if (details.isMainFrame && !details.isSameDocument) void terminals.closeOwner(ownerId)
  })
  mainWindow.on('ready-to-show', () => mainWindow?.show())
  mainWindow.on('closed', () => {
    void terminals.closeOwner(ownerId)
    mainWindow = null
  })
  mainWindow.on('close', (event) => {
    if (isQuitting) return
    event.preventDefault()
    // 全屏的窗口直接藏会在屏幕上留一块黑：先退全屏，退完再藏
    const window = mainWindow
    if (isMac && window !== null && window.isFullScreen()) {
      window.once('leave-full-screen', hideToTray)
      window.setFullScreen(false)
      return
    }
    hideToTray()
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

// ─── 托盘 ───────────────────────────────────────────────────

/** 托盘图标：打包版随 extraResources 落在 resources 根下；开发版用仓库里同一份文件 */
function trayIconPath(): string {
  if (app.isPackaged) return path.join(process.resourcesPath, 'tray.png')
  return path.join(repoRoot(), 'wem-desktop', 'resources', 'tray.png')
}

/** 等后台任务落定：轮询 daemon.activity，两个计数都归零才算（30 秒上限由调用方给） */
async function waitForSessionsToSettle(timeoutMs: number): Promise<boolean> {
  return waitForDaemonIdle(DAEMON_PORT, timeoutMs)
}

/** 退出告警：终端一份、数据根日志一份（托盘的「打开日志目录」就是它） */
function warnShutdown(message: string): void {
  writeConsole(`[shutdown] ${message}\n`, true)
  try {
    mkdirSync(daemonLogDir(), { recursive: true })
    appendFileSync(desktopLog(), `${new Date().toISOString()} ${message}\n`)
  } catch (error) {
    writeConsole(`[shutdown] 写日志失败：${String(error)}\n`, true)
  }
}

async function quitFromTray(): Promise<void> {
  await shutdownForExit({
    isDaemonOwned: () => supervisor.isOwned(),
    waitForSessionsToSettle,
    stopDaemon: () => supervisor.stop(),
    warn: warnShutdown,
    quit: () => {
      isQuitting = true
      app.quit()
    },
  })
}

// ─── 生命周期 ───────────────────────────────────────────────

async function startApp(): Promise<void> {
  await app.whenReady()
  // 控制台编码检测先于一切 [backend] 输出（GBK 终端中文转码依赖它）
  await initConsoleEncoding()
  configureRendererTransport()
  registerIpc(supervisor, menus, terminals)
  menus.install()
  supervisor.onStatus((status) => {
    // 控制台播报只此一处：状态变化写一行，失败与协议不符带上原因
    const detail =
      status.kind === 'ready'
        ? `：端口 ${status.port}，版本 ${status.version}，本次${status.owned ? '由桌面端拉起' : '复用已有的 daemon'}`
        : status.kind === 'failed'
          ? `：${status.reason}（日志 ${status.logPath}）`
          : status.kind === 'version_mismatch'
            ? `：daemon 的协议版本是 ${describeProtocolVersion(status.runningProtocol)}，本程序是 ${describeProtocolVersion(status.expectedProtocol)}——请重启它`
            : ''
    writeConsole(
      `[backend] daemon ${status.kind}${detail}\n`,
      status.kind === 'failed' || status.kind === 'version_mismatch',
    )
    // 构建哈希只回答「你跑的是哪一版」：两边不同记一行 info 就够，不拒绝（兼容只看协议版本）
    if (status.kind === 'ready' && status.version !== __WEM_GIT_VERSION__) {
      writeConsole(`[backend] 构建不同：本程序 ${__WEM_GIT_VERSION__}，daemon ${status.version}（协议版本一致，不影响连接）\n`)
    }
    if (mainWindow !== null && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send(IPC_CHANNELS.daemonOnStatus, status)
    }
    // owned 会变：菜单里「重启 daemon」的可用状态跟着刷新
    appTray?.refresh()
  })
  // 先出窗口再管 daemon：M1 要求 3 秒内出窗口，内核慢慢起不该让人对着白屏等
  createWindow()
  appTray = createTray(trayIconPath(), {
    isDaemonOwned: () => supervisor.isOwned(),
    showWindow: showMainWindow,
    openLogDir: () => void shell.openPath(daemonLogDir()),
    restartDaemon: () => void supervisor.restart(),
    quit: () => void quitFromTray().catch((error: unknown) => {
      warnShutdown(`退出流程异常：${String(error)}`)
      isQuitting = true
      app.quit()
    }),
  })
  // 结果与失败原因都由上面那个 onStatus 订阅播报，这里只负责发令
  void supervisor.ensureStarted().catch((error: unknown) => {
    writeConsole(`[backend] 拉起流程异常：${String(error)}\n`, true)
  })

  app.on('activate', showMainWindow)
}

// ─── 单实例 ─────────────────────────────────────────────────
//
// 两个实例会各拉一套窗口，第二个还抢不到 daemon 端口、连不上同一个会话：
// 抢不到锁就把自己交出去，已有实例在 second-instance 里把窗口唤到前台。

if (!app.requestSingleInstanceLock()) {
  app.quit()
} else {
  app.on('second-instance', showMainWindow)
  void startApp()
}

app.on('before-quit', () => {
  // 不走托盘菜单的退出（Cmd+Q、系统关机）也不能把 owned 的 daemon 留成孤儿。
  // 不等它退完：SIGTERM 已经发出，daemon 自己落定后台任务，退出流程不能挂住
  isQuitting = true
  void terminals.closeAll()
  void supervisor.stop()
})
