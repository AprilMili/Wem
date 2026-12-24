/**
 * 终端标签的内容：xterm.js 实例接本地会话（api/terminal）
 *
 * 整块懒加载（含 @xterm/xterm/css/xterm.css）：不开终端不进主包。进程归主进程，切标签
 * 卸载这里只断开显示；会话没挂载时把输出攒进缓冲，回来先回放缓冲再接实时。
 * 输入走 onData / onBinary → 会话 write；输出字节直接交给 xterm.write（跨块的半个汉字
 * 由 xterm 自己拼）。FitAddon 量尺寸后 resize，50ms 去抖；进程退出盖一层「重新打开 / 关闭标签」。
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import { terminalApi, type TerminalSession } from '@/api/terminal'
import { Button } from '@/components/ui/button'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { TerminalContextMenuContent } from './terminalContextMenu'
import { observeTerminalTheme, readMonoFontFamily, readTerminalTheme } from './terminalTheme'
import { registerTerminalView } from './terminalViews'

/** 拖分隔条、拉窗口会连发几十次 ResizeObserver；50ms 收拢成一次，别每次都打到 ConPTY */
const FIT_DEBOUNCE_MS = 50

function latin1Bytes(data: string): Uint8Array {
  const bytes = new Uint8Array(data.length)
  for (let index = 0; index < data.length; index++) bytes[index] = data.charCodeAt(index) & 0xff
  return bytes
}

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function TerminalView({ terminalId, onCloseTab }: { terminalId: string; onCloseTab: () => void }) {
  const session: TerminalSession | null = terminalApi().get(terminalId)
  const containerRef = useRef<HTMLDivElement>(null)
  const restartButtonRef = useRef<HTMLButtonElement>(null)
  const termRef = useRef<Terminal | null>(null)
  const [exitCode, setExitCode] = useState<number | null>(() => session?.exitCode ?? null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    const container = containerRef.current
    if (session === null || container === null) return

    const terminal = new Terminal({
      fontFamily: readMonoFontFamily(),
      fontSize: 13,
      theme: readTerminalTheme(),
      cursorBlink: true,
    })
    const fitAddon = new FitAddon()
    terminal.loadAddon(fitAddon)
    terminal.open(container)
    termRef.current = terminal

    let disposed = false
    let fitTimer: number | null = null

    const inputDisposable = terminal.onData((data) => {
      void session.write(data).catch((cause: unknown) => setError(describe(cause)))
    })
    const binaryDisposable = terminal.onBinary((data) => {
      void session.write(latin1Bytes(data)).catch((cause: unknown) => setError(describe(cause)))
    })
    const offOutput = session.subscribe((data) => terminal.write(data))
    const offExit = session.onExit((code) => {
      if (!disposed) setExitCode(code)
    })
    const offTheme = observeTerminalTheme((theme) => {
      terminal.options.theme = theme
    })

    const applyFit = (): void => {
      if (disposed) return
      fitAddon.fit()
      if (terminal.cols > 0 && terminal.rows > 0) {
        void session.resize(terminal.cols, terminal.rows).catch(() => {
          // 进程刚好退出：resize 没有意义，退出覆盖层会告诉用户
        })
      }
    }
    const scheduleFit = (): void => {
      if (fitTimer !== null) clearTimeout(fitTimer)
      fitTimer = window.setTimeout(() => {
        fitTimer = null
        applyFit()
      }, FIT_DEBOUNCE_MS)
    }
    const observer = new ResizeObserver(scheduleFit)
    observer.observe(container)
    applyFit()
    terminal.focus()

    return () => {
      disposed = true
      if (fitTimer !== null) clearTimeout(fitTimer)
      observer.disconnect()
      offTheme()
      offExit()
      offOutput()
      binaryDisposable.dispose()
      inputDisposable.dispose()
      termRef.current = null
      terminal.dispose()
    }
  }, [session])

  // 进程退出后键盘焦点从 xterm 的隐藏输入框挪到覆盖层的主操作上，别丢掉
  useEffect(() => {
    if (exitCode !== null) restartButtonRef.current?.focus()
  }, [exitCode])

  /** 重新打开进程：清屏、重开会话、收起退出覆盖层；覆盖层上的按钮与标签右键菜单走同一条 */
  const restart = useCallback(async (): Promise<void> => {
    if (session === null) return
    setError(null)
    termRef.current?.reset()
    try {
      await session.restart()
      setExitCode(null)
      termRef.current?.focus()
    } catch (cause) {
      setError(describe(cause))
    }
  }, [session])

  // 标签菜单在外壳里：把「清屏 / 重新打开」交给它一份最小句柄，视图卸载就注销
  useEffect(() => {
    if (session === null) return
    return registerTerminalView(terminalId, {
      clear: () => termRef.current?.clear(),
      restart,
    })
  }, [session, terminalId, restart])

  /** 粘贴：读系统剪贴板再交给 xterm，走和键盘输入同一条 onData → session.write */
  const paste = (): void => {
    const terminal = termRef.current
    if (terminal === null) return
    void navigator.clipboard
      .readText()
      .then((text) => {
        if (text !== '') terminal.paste(text)
      })
      .catch((cause: unknown) => console.warn('[terminal] 粘贴失败：', cause))
  }

  if (session === null) {
    return (
      <div
        className="flex h-full flex-col items-center justify-center gap-3 text-sm text-muted-foreground"
        data-terminal={terminalId}
      >
        <p>这个终端已经关闭</p>
        <Button size="sm" variant="outline" onClick={onCloseTab}>
          关闭标签
        </Button>
      </div>
    )
  }

  return (
    <div
      className="relative flex h-full min-h-0 min-w-0 flex-col bg-code-bg p-2"
      data-terminal={terminalId}
    >
      <ContextMenu>
        <ContextMenuTrigger
          render={<div ref={containerRef} className="min-h-0 min-w-0 flex-1 overflow-hidden outline-none" tabIndex={-1} />}
        />
        <TerminalContextMenuContent
          getSelection={() => termRef.current?.getSelection() ?? ''}
          onPaste={paste}
          onSelectAll={() => termRef.current?.selectAll()}
          onClear={() => termRef.current?.clear()}
          onRestart={() => void restart()}
          onCloseTab={onCloseTab}
        />
      </ContextMenu>
      {exitCode !== null && (
        <div
          role="dialog"
          aria-label="终端进程已退出"
          className="absolute inset-0 flex items-center justify-center bg-background/80"
        >
          <div className="flex flex-col items-center gap-3 rounded-md bg-surface-raised px-6 py-4 shadow-md">
            <p className="text-sm text-foreground">进程已退出（码 {exitCode}）</p>
            {error !== null && <p className="max-w-80 text-center text-xs text-danger">{error}</p>}
            <div className="flex items-center gap-2">
              <Button size="sm" variant="outline" onClick={onCloseTab}>
                关闭标签
              </Button>
              <Button
                ref={restartButtonRef}
                size="sm"
                onClick={() => {
                  void restart()
                }}
              >
                重新打开
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}