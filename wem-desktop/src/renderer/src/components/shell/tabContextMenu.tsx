/**
 * 标签与标签条的右键菜单内容（ContextMenuContent）
 *
 * 标签：先关（这一条 / 其它 / 右侧 / 全部），再按种类给动作——文件标签复制路径、在文件树里定位；
 * 会话标签复制会话 ID；终端标签重新打开、清屏。没有后端能力的项不画（`wem://` 链接、用系统程序
 * 打开都没有，记在 docs/06-clients/desktop/09 的待办里）。
 * 标签条空白处：新建对话 / 新建终端 / 全部关闭，与「+」菜单同一套动作。
 */

import { Copy, Eraser, FolderTree, MessageSquare, RotateCcw, SquareTerminal, X } from 'lucide-react'
import { terminalApi } from '@/api/terminal'
import type { LayoutTab } from '@/layout/windowModel'
import { copyText } from '@/lib/clipboard'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
} from '@/components/ui/context-menu'
import { terminalViewOf } from '@/components/terminal/terminalViews'

/** 关标签的四种范围：实现在 PaneView（要动窗格与焦点），菜单只负责发号 */
export interface TabMenuHandlers {
  close(tab: LayoutTab): void
  closeOthers(tab: LayoutTab): void
  closeRight(tab: LayoutTab): void
  closeAll(): void
  /** 在左侧文件树里展开到它并滚到可见；工作台里没有这个路径时菜单项不画 */
  reveal(tab: LayoutTab): void
}

/** 终端标签的「重新打开」：视图挂着用它自己的那条路（顺带收起退出覆盖层），没挂着直接重起进程 */
function restartTerminal(terminalId: string): void {
  const failed = (cause: unknown): void => console.warn('[terminal] 重新打开失败：', cause)
  const view = terminalViewOf(terminalId)
  if (view !== null) {
    void view.restart().catch(failed)
    return
  }
  const session = terminalApi().get(terminalId)
  if (session !== null) void session.restart().catch(failed)
}

export function TabContextMenuContent({
  tab,
  canCloseOthers,
  canCloseRight,
  canReveal,
  handlers,
}: {
  tab: LayoutTab
  canCloseOthers: boolean
  canCloseRight: boolean
  canReveal: boolean
  handlers: TabMenuHandlers
}) {
  return (
    <ContextMenuContent className="w-52">
      <ContextMenuItem onClick={() => handlers.close(tab)}>
        <X aria-hidden="true" />
        <span>关闭</span>
        <ContextMenuShortcut>Ctrl+W</ContextMenuShortcut>
      </ContextMenuItem>
      <ContextMenuItem disabled={!canCloseOthers} onClick={() => handlers.closeOthers(tab)}>
        关闭其它
      </ContextMenuItem>
      <ContextMenuItem disabled={!canCloseRight} onClick={() => handlers.closeRight(tab)}>
        关闭右侧
      </ContextMenuItem>
      <ContextMenuItem onClick={() => handlers.closeAll()}>全部关闭</ContextMenuItem>
      {tab.filePath !== undefined && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => copyText(tab.filePath ?? '')}>
            <Copy aria-hidden="true" />
            复制路径
          </ContextMenuItem>
          {canReveal && (
            <ContextMenuItem onClick={() => handlers.reveal(tab)}>
              <FolderTree aria-hidden="true" />
              在文件树中定位
            </ContextMenuItem>
          )}
        </>
      )}
      {tab.kind === 'chat' && tab.sessionId !== undefined && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => copyText(tab.sessionId ?? '')}>
            <Copy aria-hidden="true" />
            复制会话 ID
          </ContextMenuItem>
        </>
      )}
      {tab.kind === 'terminal' && tab.terminalId !== undefined && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => restartTerminal(tab.terminalId ?? '')}>
            <RotateCcw aria-hidden="true" />
            重新打开
          </ContextMenuItem>
          <ContextMenuItem
            disabled={terminalViewOf(tab.terminalId) === null}
            onClick={() => terminalViewOf(tab.terminalId ?? '')?.clear()}
          >
            <Eraser aria-hidden="true" />
            清屏
          </ContextMenuItem>
        </>
      )}
    </ContextMenuContent>
  )
}

export function TabStripContextMenuContent({
  onNewChat,
  onNewTerminal,
  terminalDisabled,
  terminalDisabledHint,
  onCloseAll,
}: {
  onNewChat(): void
  onNewTerminal(): void
  terminalDisabled: boolean
  terminalDisabledHint: string
  onCloseAll(): void
}) {
  return (
    <ContextMenuContent className="w-52">
      <ContextMenuItem onClick={onNewChat}>
        <MessageSquare aria-hidden="true" />
        新建对话
      </ContextMenuItem>
      <ContextMenuItem disabled={terminalDisabled} onClick={onNewTerminal}>
        <SquareTerminal aria-hidden="true" />
        <span>新建终端</span>
        {terminalDisabled && (
          <span className="ml-auto text-muted-foreground">{terminalDisabledHint}</span>
        )}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={onCloseAll}>全部关闭</ContextMenuItem>
    </ContextMenuContent>
  )
}