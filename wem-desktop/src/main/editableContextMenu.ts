/**
 * 可编辑目标上的原生右键菜单（输入框、文本域、contenteditable）
 *
 * Electron 不替页面画右键菜单：不接 webContents 的 context-menu 事件，输入框上右键什么都不弹。
 * 可编辑目标弹一份系统剪贴板菜单（剪切 / 复制 / 粘贴 / 全选），条目走 role——动作由 Chromium
 * 对当前焦点目标执行，主进程不碰剪贴板也不碰文本；不可编辑的目标不弹，那些面由界面自己的
 * ContextMenu 画。哪一项可用看 editFlags（没有选区时剪切与复制不可用）。
 *
 * 这里只造数据，Electron 只以类型出现，node --test 里直接验得了。
 */

import type { ContextMenuParams, MenuItemConstructorOptions } from 'electron'
import type { EditableContextMenuEntry } from '../shared/ipcChannels'

export function editableContextMenu(
  params: Pick<ContextMenuParams, 'isEditable' | 'editFlags'>,
): EditableContextMenuEntry[] | null {
  if (!params.isEditable) return null
  const flags = params.editFlags
  return [
    { role: 'cut', label: '剪切', accelerator: 'CmdOrCtrl+X', enabled: flags.canCut },
    { role: 'copy', label: '复制', accelerator: 'CmdOrCtrl+C', enabled: flags.canCopy },
    { role: 'paste', label: '粘贴', accelerator: 'CmdOrCtrl+V', enabled: flags.canPaste },
    { role: 'selectAll', label: '全选', accelerator: 'CmdOrCtrl+A', enabled: flags.canSelectAll },
  ]
}

/** 条目 → Electron 菜单模板：四项一组，不需要分隔线 */
export function editableContextMenuTemplate(
  entries: readonly EditableContextMenuEntry[],
): MenuItemConstructorOptions[] {
  return entries.map((entry) => ({
    role: entry.role,
    label: entry.label,
    accelerator: entry.accelerator,
    enabled: entry.enabled,
  }))
}