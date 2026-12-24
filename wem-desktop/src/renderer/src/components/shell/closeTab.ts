/**
 * 关标签：窗格的关闭钮（PaneView）、Ctrl+W 菜单与快捷键走同一条路
 *
 * 文件标签有没保存的改动时先问一句；关掉后它的编辑会话一并忘掉（重新打开是干净的）。
 */
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { useWindowStore } from '@/layout/windowStore'
import { activeTab, type LayoutTab } from '@/layout/windowModel'
import { terminalApi } from '@/api/terminal'

/** 关一个标签：有未保存的代码改动先确认，关掉后忘掉它的编辑会话 */
export function closeTabWithConfirm(tab: LayoutTab): void {
  if (isDirtyTab(tab)) {
    if (!window.confirm(`「${tab.title}」有未保存的改动，确定关闭？`)) return
  }
  closeTabNow(tab)
}

/**
 * 一次关一批标签（关闭其它 / 关闭右侧 / 全部关闭）：这一批里只要有没保存的改动就问一次，
 * 取消就一个都不关。返回是否真的关了。
 */
export function closeTabsWithConfirm(tabs: readonly LayoutTab[]): boolean {
  const dirty = tabs.filter(isDirtyTab)
  if (dirty.length > 0 && !window.confirm(`有 ${dirty.length} 个标签有未保存的改动，确定关闭？`)) {
    return false
  }
  for (const tab of tabs) closeTabNow(tab)
  return true
}

function isDirtyTab(tab: LayoutTab): boolean {
  return tab.filePath !== undefined && isDirty(useFileEditorStore.getState().sessions[tab.filePath])
}

/** 关掉一个标签：布局里摘掉、忘掉它的编辑会话，终端标签收掉本地进程（不再问） */
function closeTabNow(tab: LayoutTab): void {
  useWindowStore.getState().closeTab(tab.id)
  if (tab.filePath !== undefined) useFileEditorStore.getState().forget(tab.filePath)
  if (tab.kind === 'terminal' && tab.terminalId !== undefined) {
    // 关标签 = 收掉这个本地终端（kill 后等退出）；会话已失效也只是 no-op
    void terminalApi()
      .close(tab.terminalId)
      .catch((error: unknown) => console.warn('[terminal] 关闭终端失败：', error))
  }
}

/** Ctrl+W：关焦点窗格里正开着的那个标签；空窗格什么都不做 */
export function closeActiveTab(): void {
  const tab = activeTab(useWindowStore.getState().panes)
  if (tab !== null) closeTabWithConfirm(tab)
}
