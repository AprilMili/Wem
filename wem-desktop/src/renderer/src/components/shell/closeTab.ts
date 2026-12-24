/**
 * 关标签：窗格的关闭钮（PaneView）、Ctrl+W 菜单与快捷键走同一条路
 *
 * 文件标签有没保存的改动时先问一句；关掉后它的编辑会话一并忘掉（重新打开是干净的）。
 */
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { useWindowStore } from '@/layout/windowStore'
import { activeTab, type LayoutTab } from '@/layout/windowModel'

/** 关一个标签：有未保存的代码改动先确认，关掉后忘掉它的编辑会话 */
export function closeTabWithConfirm(tab: LayoutTab): void {
  if (tab.filePath !== undefined && isDirty(useFileEditorStore.getState().sessions[tab.filePath])) {
    if (!window.confirm(`「${tab.title}」有未保存的改动，确定关闭？`)) return
  }
  useWindowStore.getState().closeTab(tab.id)
  if (tab.filePath !== undefined) useFileEditorStore.getState().forget(tab.filePath)
}

/** Ctrl+W：关焦点窗格里正开着的那个标签；空窗格什么都不做 */
export function closeActiveTab(): void {
  const tab = activeTab(useWindowStore.getState().panes)
  if (tab !== null) closeTabWithConfirm(tab)
}
