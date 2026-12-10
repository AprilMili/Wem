/**
 * sidecar 子进程：拉起、盯结束、收走
 *
 * 日志不中转：子进程的 stdout/stderr 直接接到同一个文件句柄上（append），由操作
 * 系统写。崩溃现场的最后一句话不会因为 Node 的事件循环忙而丢，也不必在退出路径
 * 上抢着 flush。
 */

import { spawn } from 'node:child_process'
import { closeSync, existsSync, mkdirSync, openSync } from 'node:fs'
import path from 'node:path'

export interface SidecarSpec {
  /** 可执行文件：开发版指 wem-rs/target/debug/wem.exe，安装版指 resources/backend */
  command: string
  /** 子命令与参数，如 ['daemon','--host','127.0.0.1','--port','6810'] */
  args: string[]
  /** 工作目录（daemon 找 wem.json 时优先看当前目录） */
  cwd: string
  /** 可执行文件不存在时补在失败原因后面的一句话（开发模式提示怎么编出来） */
  missingHint?: string
}

export interface SidecarExit {
  code: number | null
  signal: NodeJS.Signals | null
  /** spawn 本身失败（exe 不存在、没有执行权限）时的一句话；正常退出为 undefined */
  error?: string
}

export interface Sidecar {
  /** 进程结束（被我们收掉也算）时 resolve，只 resolve 一次 */
  readonly exited: Promise<SidecarExit>
  /** 请求退出：SIGTERM，超时强杀 */
  stop(): Promise<void>
}

/**
 * 收走前的等待上限。daemon 收到 SIGTERM 要落定后台任务、关数据库，5 秒内没退
 * 说明它卡住了，再等就是让用户看着窗口关不掉。
 */
const STOP_TIMEOUT_MS = 5000

export function startSidecar(spec: SidecarSpec, logFile: string): Sidecar {
  // 二进制不存在是配置问题，不是崩溃：抛出去让 supervisor 立刻判 failed，
  // 不走崩溃重启预算（连拉 4 次同一个不存在的路径只是白烧日志）
  if (!existsSync(spec.command)) {
    const hint = spec.missingHint === undefined ? '' : `；${spec.missingHint}`
    throw new Error(`找不到 daemon 可执行文件：${spec.command}${hint}`)
  }
  mkdirSync(path.dirname(logFile), { recursive: true })
  const logHandle = openSync(logFile, 'a')
  let child: ReturnType<typeof spawn>
  try {
    child = spawn(spec.command, spec.args, {
      cwd: spec.cwd,
      // 子进程继承这个句柄写日志；我们这份副本随即关掉，不占着文件
      stdio: ['ignore', logHandle, logHandle],
      windowsHide: true,
      // daemon 的日志级别走 RUST_LOG，不设就是 info
      env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'info' },
    })
  } finally {
    closeSync(logHandle)
  }

  let settled = false
  let settle: (exit: SidecarExit) => void = () => {}
  const exited = new Promise<SidecarExit>((resolve) => {
    settle = resolve
  })
  const finish = (exit: SidecarExit): void => {
    if (settled) return
    settled = true
    settle(exit)
  }
  child.on('exit', (code, signal) => finish({ code, signal }))
  // spawn 失败（exe 不存在等）只走 error，不会有 exit；不接住就永远等下去
  child.on('error', (error) => finish({ code: null, signal: null, error: error.message }))

  return {
    exited,
    async stop(): Promise<void> {
      if (settled) return
      child.kill()
      const timedOut = await Promise.race([
        exited.then(() => false),
        new Promise<boolean>((resolve) => {
          setTimeout(() => resolve(true), STOP_TIMEOUT_MS).unref()
        }),
      ])
      if (timedOut && !settled) child.kill('SIGKILL')
    },
  }
}