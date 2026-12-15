/**
 * 对话标签的打开方式：新建一块空白对话 / 打开某条会话 / 打开最近一条会话
 *
 * 一条会话一个标签（id 是 chat:<会话 id>）；还没建的空白对话也是自己的标签（chat:new:…），
 * 分片按标签 id 存（agentStore.newBlank 先建好分片，面板挂上时 attach）。会话在第一句话发出时
 * 才建（见 agentStore.send），建的文件夹就是这里点名的那个：从哪个列表点的「新建对话」就归哪个
 * 文件夹——个人空间列表给个人空间的路径，工作台列表给工作台选的文件夹。
 * 没有列表可依赖的地方（菜单、空窗格的按钮、输入框里的 /new）用「当前的文件夹」：工作台选中的
 * 那个，没选就归个人空间；两样都没有就不替用户猜，把侧边栏切到工作台让他先选一个。
 */

import { useAgentStore } from '@/stores/agentStore'
import { useFolderStore } from '@/stores/folderStore'
import { chatTabFor, newBlankChatTab } from '@/layout/windowModel'
import { useWindowStore } from '@/layout/windowStore'

export function newChatIn(folder: string): void {
  const tab = newBlankChatTab()
  useAgentStore.getState().newBlank(tab.id, folder)
  useWindowStore.getState().openTab(tab)
}

export function newChatInCurrentFolder(): void {
  const folders = useFolderStore.getState()
  const folder = folders.dir ?? (folders.personalDir === '' ? null : folders.personalDir)
  if (folder === null) {
    useWindowStore.getState().setSidebarView('files')
    return
  }
  newChatIn(folder)
}

/** 打开一条会话的标签：已经开着（有个标签绑着它）就切过去，否则开它自己的标签 */
export function openSessionTab(session: { id: string; title: string }): void {
  const windowStore = useWindowStore.getState()
  for (const tab of Object.values(windowStore.panes.tabs)) {
    if (tab.sessionId === session.id) {
      windowStore.focusTab(tab.id)
      return
    }
  }
  windowStore.openTab(chatTabFor(session))
}

/** 命令面板的「对话」：打开最近一条会话的标签；一条都没有就新开一块空白对话 */
export async function openLatestChat(): Promise<void> {
  const agent = useAgentStore.getState()
  await agent.refreshSessions()
  const latest = [...useAgentStore.getState().sessions].sort((a, b) => b.updated_at.localeCompare(a.updated_at))[0]
  if (latest !== undefined) openSessionTab(latest)
  else newChatInCurrentFolder()
}
