/**
 * 本地终端（Electron 主进程侧）：node-pty 起伪终端，输出按原始字节经 IPC 推给渲染端
 *
 * 终端只是前端的本地能力：不经 daemon、不走 RPC，也不和 agent 的后台命令工具共用任何状态。
 * 每个终端归发起它的窗口（webContents）所有；输出与退出各一条推送通道，别的窗口写不动它。
 * 整页重载会换掉整份文档，旧页的终端在这里全部收掉；HMR 只换模块、不触发导航，残留的终端
 * 留到关窗（closeOwner / closeAll）时一并收。
 */

import { statSync } from 'node:fs'
import { homedir } from 'node:os'
import { spawn, type IPty } from 'node-pty'
import type { WebContents } from 'electron'
import { IPC_CHANNELS } from '../shared/ipcChannels'

/**
 * 关终端时等进程退出的上限。Windows ConPTY 在进程退出后最多隔 1 秒才发退出回调
 * （windowsPtyAgent 的 FLUSH_DATA_INTERVAL），3 秒够它走完；再久就按残留处理，不卡住关标签。
 */
const CLOSE_TIMEOUT_MS = 3_000

/** 渲染端交给主进程的创建参数（校验在 ipc.ts；这里只认已经合法的值） */
export interface TerminalRequest {
  cwd?: string
  cols: number
  rows: number
}

interface ManagedTerminal {
  id: string
  owner: WebContents
  ownerId: number
  pty: IPty
  /** 进程退出时 resolve：close 等它落定 */
  exited: Promise<void>
  resolveExited(): void
}

interface ShellSpec {
  file: string
  args: string[]
}

/**
 * 终端里的 shell：Windows 用系统自带的 powershell.exe（ConPTY 跑），其它平台尊重用户的
 * $SHELL，没设就 /bin/sh。env 继承桌面端的进程环境。
 */
function shellSpec(): ShellSpec {
  if (process.platform === 'win32') return { file: 'powershell.exe', args: [] }
  return { file: process.env['SHELL'] || '/bin/sh', args: [] }
}

function resolveCwd(cwd: string | undefined): string {
  if (cwd === undefined) return homedir()
  let isDirectory = false
  try {
    isDirectory = statSync(cwd).isDirectory()
  } catch {
    throw new Error(`终端的工作目录打不开：${cwd}`)
  }
  if (!isDirectory) throw new Error(`终端的工作目录不是文件夹：${cwd}`)
  return cwd
}

/** node-pty 交回的是字符串（两端都按 UTF-8 解码）；送给 xterm 前还原成字节，跨块的半个字由 xterm 拼 */
function utf8Bytes(data: string): Uint8Array {
  return new Uint8Array(Buffer.from(data, 'utf8'))
}

function send(owner: WebContents, channel: string, payload: unknown): void {
  if (owner.isDestroyed()) return
  owner.send(channel, payload)
}

export class TerminalManager {
  private readonly terminals = new Map<string, ManagedTerminal>()
  private nextId = 0

  /** 起一个终端，返回它的 id；cwd 由渲染端给（工作台文件夹），不存在就抛给界面 */
  create(owner: WebContents, request: TerminalRequest): string {
    const cwd = resolveCwd(request.cwd)
    const shell = shellSpec()
    const pty = spawn(shell.file, shell.args, {
      name: 'xterm-256color',
      cols: request.cols,
      rows: request.rows,
      cwd,
      env: process.env,
      // Windows 明确用 ConPTY（Win10 1809+ 自带）：node-pty 默认在旧系统会退回 winpty，我们只要新的那条
      ...(process.platform === 'win32' ? { useConpty: true } : {}),
    })
    const id = `terminal-${++this.nextId}`
    let resolveExited = (): void => {}
    const exited = new Promise<void>((resolve) => {
      resolveExited = resolve
    })
    const terminal: ManagedTerminal = { id, owner, ownerId: owner.id, pty, exited, resolveExited }
    this.terminals.set(id, terminal)

    pty.onData((data) => {
      send(owner, IPC_CHANNELS.terminalOnOutput, { id, data: utf8Bytes(data) })
    })
    pty.onExit(({ exitCode }) => {
      // 先摘表再通知：退出事件到渲染端时 count() 已经是新的，关标签后的残留校验不跟回调赛跑
      if (this.terminals.get(id) === terminal) this.terminals.delete(id)
      resolveExited()
      send(owner, IPC_CHANNELS.terminalOnExited, { id, exitCode })
    })
    return id
  }

  write(callerId: number, id: string, data: string | Uint8Array): void {
    const terminal = this.owned(callerId, id)
    terminal.pty.write(typeof data === 'string' ? data : Buffer.from(data))
  }

  resize(callerId: number, id: string, cols: number, rows: number): void {
    this.owned(callerId, id).pty.resize(cols, rows)
  }

  /** 关一个终端：kill 后等进程退出；已经退出或不在表里当 no-op（关标签是幂等的） */
  async close(callerId: number, id: string): Promise<void> {
    const terminal = this.terminals.get(id)
    if (terminal === undefined) return
    if (terminal.ownerId !== callerId) throw new Error('不能关别的窗口的终端')
    await this.closeTerminal(terminal)
  }

  /** 收掉某个窗口的全部终端：整页重载、窗口关闭时调 */
  async closeOwner(ownerId: number): Promise<void> {
    const owned = [...this.terminals.values()].filter((terminal) => terminal.ownerId === ownerId)
    await Promise.all(owned.map((terminal) => this.closeTerminal(terminal)))
  }

  /** 退出应用时收掉全部窗口的终端 */
  async closeAll(): Promise<void> {
    await Promise.all([...this.terminals.values()].map((terminal) => this.closeTerminal(terminal)))
  }

  /** 活着的终端数：只给 e2e 验证关标签 / 重载后没有残留，不参与业务 */
  count(): number {
    return this.terminals.size
  }

  private owned(callerId: number, id: string): ManagedTerminal {
    const terminal = this.terminals.get(id)
    if (terminal === undefined) throw new Error(`终端不存在或已经退出：${id}`)
    if (terminal.ownerId !== callerId) throw new Error('不能操作别的窗口的终端')
    return terminal
  }

  private async closeTerminal(terminal: ManagedTerminal): Promise<void> {
    // 并发来的两次关闭（关标签 + 窗口关闭）：第二次等同一个退出 promise 就行
    try {
      terminal.pty.kill()
    } catch {
      // 进程可能已经走了，下面按退出事件或超时收拾
    }
    const exitedInTime = await new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => resolve(false), CLOSE_TIMEOUT_MS)
      void terminal.exited.then(() => {
        clearTimeout(timer)
        resolve(true)
      })
    })
    if (!exitedInTime) {
      // kill 已经发出去，退出回调却没回来：把句柄摘掉，别让计数永远挂着这个终端
      this.terminals.delete(terminal.id)
    }
  }
}