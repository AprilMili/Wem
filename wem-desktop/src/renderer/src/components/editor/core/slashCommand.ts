import { domToMarkdown, removeTextRange } from './InlineParser'

/**
 * 斜杠命令选中一项时，从块里拿掉 "/过滤词"，交回剩下的行内 Markdown。
 * 偏移是 DOM 文字偏移：块里有行内格式时，它和 markdown 字符串下标不是一回事。
 * 鼠标点菜单和按回车都走这里。
 */
export function slashCommandContent(el: HTMLElement, slashOffset: number, filterLen: number): string {
  removeTextRange(el, slashOffset, slashOffset + 1 + filterLen)
  return domToMarkdown(el)
}