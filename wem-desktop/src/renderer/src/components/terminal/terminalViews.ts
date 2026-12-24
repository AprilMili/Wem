/**
 * 终端视图登记表：同一个终端标签，xterm 实例住在 TerminalView 里，标签菜单却在外壳。
 *
 * 「清屏」和「重新打开」要动 xterm（清屏）与视图的退出覆盖层（重新打开），所以视图挂上时按
 * terminalId 登记一份最小句柄、卸下时注销；切到别的标签视图就卸了，这时菜单只剩进程级的动作
 * （直接经 api/terminal 重起）。
 */

export interface TerminalViewHandle {
  /** 清屏（xterm 的 clear，清掉当前屏与滚动缓冲） */
  clear(): void
  /** 重新打开进程：清屏、重开会话、收起退出覆盖层（与覆盖层上的按钮同一条路） */
  restart(): Promise<void>
}

const views = new Map<string, TerminalViewHandle>()

/** 登记一个挂着的终端视图；返回注销函数 */
export function registerTerminalView(terminalId: string, handle: TerminalViewHandle): () => void {
  views.set(terminalId, handle)
  return () => {
    if (views.get(terminalId) === handle) views.delete(terminalId)
  }
}

export function terminalViewOf(terminalId: string): TerminalViewHandle | null {
  return views.get(terminalId) ?? null
}