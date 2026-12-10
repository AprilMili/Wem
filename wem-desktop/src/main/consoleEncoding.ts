/**
 * 主进程的控制台输出：编码探测与统一出口
 *
 * dev 链路（electron → electron-vite → npm → 终端）对 stdout 是字节透传，代码页
 * 936 的终端显示 UTF-8 中文会乱码，所以先探一次活动代码页（chcp），GBK 终端按
 * GBK 转码再写。TTY 场景 Node 走宽字符 API，本来就正确，不探也不转。
 */

import { execFile } from 'node:child_process'
import iconv from 'iconv-lite'

/** 终端期望的输出编码：启动时 initConsoleEncoding 决定 */
let consoleEncoding = 'utf8'

/** 启动时检测一次活动代码页 */
export async function initConsoleEncoding(): Promise<void> {
  if (process.platform !== 'win32' || process.stdout.isTTY) return
  try {
    const out = await new Promise<string>((resolve, reject) => {
      execFile('chcp.com', [], { timeout: 2000 }, (error, stdout) =>
        error ? reject(error) : resolve(String(stdout)),
      )
    })
    const matched = /:\s*(\d+)/.exec(out)
    if (matched && matched[1] === '936') consoleEncoding = 'gbk'
  } catch (error) {
    // 探不到代码页就按 UTF-8 直写（UTF-8 终端不受影响）；留痕后继续
    console.warn('[console] chcp 探测失败，按 UTF-8 直写：', error)
  }
}

/** 中文日志统一出口：GBK 终端转码后写，其余原样 */
export function writeConsole(text: string, err = false): void {
  const data = consoleEncoding === 'utf8' ? text : iconv.encode(text, consoleEncoding)
  ;(err ? process.stderr : process.stdout).write(data)
}