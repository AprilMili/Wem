/**
 * 「打开文件夹」在应用里的接线：系统对话框 → 打开成一个工作台（上下文、会话、知识库一起换，
 * 见 enterContext），失败报到界面。规则本身在 pickAndOpenFolder（lib/pickFolder.ts，有单测）；
 * 这里只把真实的依赖接上。工作台侧边栏、工作台切换器、会话页的「打开文件夹」都走这一条。
 */

import { showOpenDialog } from '@/api/fs'
import { enterContext } from '@/lib/enterContext'
import { pickAndOpenFolder } from '@/lib/pickFolder'
import { useWorkspaceStore } from '@/stores/workspaceStore'

export async function pickFolderToOpen(): Promise<void> {
  await pickAndOpenFolder({
    pickPath: () => showOpenDialog(),
    open: (dir) => enterContext({ kind: 'workbench', folder: dir }),
    report: (message) => {
      console.error('[folder]', message)
      useWorkspaceStore.setState({ error: message })
    },
  })
}
