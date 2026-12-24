/**
 * 终端正文的右键菜单：复制选区 / 粘贴 / 全选 / 清屏 / 重新打开 / 关闭标签
 *
 * 作用对象是当前挂着的那个 xterm 实例（选区、全选、清屏都是它的事），进程重开走会话的 restart。
 * 没有「复制路径」「用系统程序打开」这类项：终端里没有文件对象，也没有打开外部程序的桥。
 *
 * 组件函数在菜单打开那一刻才跑，所以 getSelection() 读到的是右键时的实时选区。
 */

import { ClipboardPaste, Copy, Eraser, RotateCcw, TextSelect, X } from 'lucide-react'
import { copyText } from '@/lib/clipboard'
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from '@/components/ui/context-menu'

export function TerminalContextMenuContent({
  getSelection,
  onPaste,
  onSelectAll,
  onClear,
  onRestart,
  onCloseTab,
}: {
  /** 当前选区文本（没有选区是空串）；打开菜单时读一次 */
  getSelection(): string
  onPaste(): void
  onSelectAll(): void
  onClear(): void
  onRestart(): void
  onCloseTab(): void
}) {
  const selection = getSelection()
  return (
    <ContextMenuContent className="w-44">
      <ContextMenuItem disabled={selection.length === 0} onClick={() => copyText(selection)}>
        <Copy aria-hidden="true" />
        复制
      </ContextMenuItem>
      <ContextMenuItem onClick={onPaste}>
        <ClipboardPaste aria-hidden="true" />
        粘贴
      </ContextMenuItem>
      <ContextMenuItem onClick={onSelectAll}>
        <TextSelect aria-hidden="true" />
        全选
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={onClear}>
        <Eraser aria-hidden="true" />
        清屏
      </ContextMenuItem>
      <ContextMenuItem onClick={onRestart}>
        <RotateCcw aria-hidden="true" />
        重新打开
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={onCloseTab}>
        <X aria-hidden="true" />
        关闭标签
      </ContextMenuItem>
    </ContextMenuContent>
  )
}