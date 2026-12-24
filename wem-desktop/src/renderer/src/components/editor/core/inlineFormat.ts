/**
 * 行内格式的右键入口：把「加粗 / 斜体 / 行内代码 / 高亮 / 行内公式 / 清除格式」落到当前文字选区上。
 *
 * 与浮动工具条（popups/InlineToolbar）共用 InlineParser 的同一组原语，全走 DOM 节点操作，
 * 不依赖可编辑区此刻是否拿着焦点（右键菜单的点击会挪走焦点）。这里多做一件事：确认选区
 * 还落在要格式化的那个块的可编辑区里——跨块或折叠的选区做不了行内格式。
 */

import { findEditable } from './SelectionManager'
import { domToMarkdown, normalizeInline, removeAllFormats, renderMathInElement, toggleInlineWrap } from './InlineParser'

export interface InlineFormatCommand {
  id: string
  label: string
  shortcut: string
  run(editable: HTMLElement): void
}

export const INLINE_FORMATS: readonly InlineFormatCommand[] = [
  { id: 'bold', label: '加粗', shortcut: 'Ctrl+B', run: (editable) => toggleInlineWrap(editable, 'strong') },
  { id: 'italic', label: '斜体', shortcut: 'Ctrl+I', run: (editable) => toggleInlineWrap(editable, 'em') },
  { id: 'underline', label: '下划线', shortcut: 'Ctrl+U', run: (editable) => toggleInlineWrap(editable, 'u') },
  { id: 'code', label: '行内代码', shortcut: 'Ctrl+E', run: (editable) => toggleInlineWrap(editable, 'code') },
  { id: 'highlight', label: '高亮', shortcut: 'Ctrl+Shift+H', run: (editable) => toggleInlineWrap(editable, 'mark') },
  {
    id: 'math',
    label: '行内公式',
    shortcut: 'Ctrl+M',
    run: (editable) => {
      toggleInlineWrap(editable, 'span', 'inline-math')
      renderMathInElement(editable)
    },
  },
  { id: 'clear', label: '清除格式', shortcut: 'Ctrl+\\', run: (editable) => removeAllFormats(editable) },
]

/** 选区落在 blockId 的可编辑区里就交回那个可编辑元素；跨块、折叠都返回 null */
export function editableWithSelection(blockId: string): HTMLElement | null {
  const selection = window.getSelection()
  if (selection === null || selection.rangeCount === 0 || selection.isCollapsed) return null
  const editable = findEditable(blockId)
  if (editable === null) return null
  return editable.contains(selection.getRangeAt(0).commonAncestorContainer) ? editable : null
}

export function canFormatBlock(blockId: string): boolean {
  return editableWithSelection(blockId) !== null
}

/** 套上（或去掉）一种行内格式，返回改完的块正文 markdown；选区不在这个块里返回 null */
export function applyInlineFormat(format: InlineFormatCommand, blockId: string): string | null {
  const editable = editableWithSelection(blockId)
  if (editable === null) return null
  format.run(editable)
  normalizeInline(editable)
  return domToMarkdown(editable)
}