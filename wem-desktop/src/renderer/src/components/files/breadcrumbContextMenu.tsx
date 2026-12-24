/**
 * 面包屑一段（工作台名 / 文件夹 / 文件名）的右键菜单：复制路径、复制相对路径
 *
 * 「用系统程序打开」没有 preload 桥（白名单里没有打开外部程序，见 docs/06-clients/desktop/05-editor.md），
 * 不画假项。相对路径点在工作台名自己那一段上没有（它就是基准），那一段只给复制路径。
 */

import type { ReactElement } from 'react'
import { Copy } from 'lucide-react'
import { copyText } from '@/lib/clipboard'
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from '@/components/ui/context-menu'

export function BreadcrumbSegmentMenu({
  trigger,
  absolutePath,
  relativePath,
}: {
  /** 触发元素（面包屑那一段本身）：右键落在它上面出菜单 */
  trigger: ReactElement
  absolutePath: string
  /** 相对工作台文件夹的路径；工作台名自己那一段没有（null） */
  relativePath: string | null
}) {
  return (
    <ContextMenu>
      <ContextMenuTrigger render={trigger} />
      <ContextMenuContent className="w-44">
        <ContextMenuItem onClick={() => copyText(absolutePath)}>
          <Copy aria-hidden="true" />
          复制路径
        </ContextMenuItem>
        {relativePath !== null && (
          <ContextMenuItem onClick={() => copyText(relativePath)}>
            <Copy aria-hidden="true" />
            复制相对路径
          </ContextMenuItem>
        )}
      </ContextMenuContent>
    </ContextMenu>
  )
}