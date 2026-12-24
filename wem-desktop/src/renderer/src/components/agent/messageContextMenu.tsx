/**
 * 对话消息的右键菜单内容
 *
 * 用户 / 助手消息：复制（助手正文是 Markdown 源码，复制即 Markdown）。
 * 工具卡：复制输出、复制参数。图片块：复制路径。
 *
 * 没有后端能力、不画的项：用户消息「编辑后重发」（没有改写历史的 RPC）、助手「从这条重试 / 回退」
 * （协议有 session.rewind_*，桌面端没接过回退界面）、工具产物「打开 / 定位文件」与图片「复制图片 /
 * 用系统程序打开」（preload 桥没有打开系统程序与读剪贴板图片的通道，协议图片块只给路径）。
 */

import { Copy } from 'lucide-react'
import { ContextMenuContent, ContextMenuItem } from '@/components/ui/context-menu'
import { copyText } from '@/lib/clipboard'

export function MessageMenuContent({ text }: { text: string }) {
  return (
    <ContextMenuContent className="w-36">
      <ContextMenuItem disabled={text.length === 0} onClick={() => copyText(text)}>
        <Copy aria-hidden="true" />
        复制
      </ContextMenuItem>
    </ContextMenuContent>
  )
}

export function ToolMenuContent({ output, argsJson }: { output: string; argsJson: string }) {
  const hasArgs = argsJson.length > 0 && argsJson !== '{}'
  return (
    <ContextMenuContent className="w-40">
      <ContextMenuItem disabled={output.length === 0} onClick={() => copyText(output)}>
        <Copy aria-hidden="true" />
        复制输出
      </ContextMenuItem>
      {hasArgs && (
        <ContextMenuItem onClick={() => copyText(argsJson)}>
          <Copy aria-hidden="true" />
          复制参数
        </ContextMenuItem>
      )}
    </ContextMenuContent>
  )
}

export function ImageBlockMenuContent({ path }: { path: string }) {
  return (
    <ContextMenuContent className="w-40">
      <ContextMenuItem onClick={() => copyText(path)}>
        <Copy aria-hidden="true" />
        复制路径
      </ContextMenuItem>
    </ContextMenuContent>
  )
}