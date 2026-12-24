/**
 * 「打开文件夹」在应用里的接线：系统对话框 → 选它当工作台的文件夹，侧边栏切到工作台的文件视图；
 * 失败报到界面。规则本身在 pickAndOpenFolder（lib/pickFolder.ts，有单测）；这里只把真实的依赖接上。
 * 工作台视图的文件夹选择器、会话页的「打开文件夹」都走这一条。
 */

import { showOpenDialog } from '@/api/fs'
import { pickAndOpenFolder } from '@/lib/pickFolder'
import { useFolderStore } from '@/stores/folderStore'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'

export async function pickFolderToOpen(): Promise<void> {
  await pickAndOpenFolder({
    pickPath: () => showOpenDialog('directory'),
    open: async (dir) => {
      useFolderStore.getState().setDir(dir)
      useWindowStore.getState().setSidebarView('files')
    },
    report: (message) => {
      console.error('[folder]', message)
      useWorkspaceStore.setState({ error: message })
    },
  })
}
