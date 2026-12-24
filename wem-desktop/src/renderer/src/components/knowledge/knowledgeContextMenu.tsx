/**
 * 知识库面板的右键菜单内容：左侧工作台「知识库」区头部与右侧知识库面板
 *
 * 「初始化知识库…」「刷新」「复制路径」都有现成能力（InitKnowledgeDialog、workspaceStore.discover /
 * refresh、剪贴板）；「在文件管理器中打开」没有 preload 桥（白名单里没有打开外部程序），不画假项。
 */

import { BookPlus, Copy, RefreshCw } from 'lucide-react'
import { copyText } from '@/lib/clipboard'
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from '@/components/ui/context-menu'

export function WorkspaceKnowledgeMenuContent({
  root,
  onInit,
  onRefresh,
}: {
  /** 工作台文件夹的绝对路径 */
  root: string
  onInit(): void
  onRefresh(): void
}) {
  return (
    <ContextMenuContent className="w-52">
      <ContextMenuItem onClick={onInit}>
        <BookPlus aria-hidden="true" />
        初始化知识库…
      </ContextMenuItem>
      <ContextMenuItem onClick={onRefresh}>
        <RefreshCw aria-hidden="true" />
        刷新
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={() => copyText(root)}>
        <Copy aria-hidden="true" />
        复制路径
      </ContextMenuItem>
    </ContextMenuContent>
  )
}

export function RightKnowledgeMenuContent({
  root,
  onRefresh,
}: {
  /** 全局知识库的根目录；还没打开时是 null */
  root: string | null
  onRefresh(): void
}) {
  return (
    <ContextMenuContent className="w-44">
      <ContextMenuItem onClick={onRefresh}>
        <RefreshCw aria-hidden="true" />
        刷新
      </ContextMenuItem>
      {root !== null && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => copyText(root)}>
            <Copy aria-hidden="true" />
            复制路径
          </ContextMenuItem>
        </>
      )}
    </ContextMenuContent>
  )
}