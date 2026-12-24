/**
 * 打开一个终端标签：在当前工作台文件夹里起本地终端，再把它的标签开进焦点窗格
 *
 * 所有入口（文件树头、窗格「+」菜单、命令面板、Ctrl + 反引号）都走这里：终端的工作目录固定是
 * 工作台文件夹，没有工作台就不起进程；起进程失败（桥不在、目录没了）原样抛给调用方展示。
 */

import { INITIAL_TERMINAL_COLS, INITIAL_TERMINAL_ROWS, terminalApi } from '@/api/terminal'
import { useWindowStore } from '@/layout/windowStore'
import { useFolderStore } from '@/stores/folderStore'

/** 当前环境有没有终端能力（Electron 的 preload 桥在才有） */
export function isTerminalAvailable(): boolean {
  return terminalApi().available
}

export async function openTerminalTab(): Promise<void> {
  const folder = useFolderStore.getState().dir
  if (folder === null) throw new Error('先在左侧打开一个工作台文件夹')
  const api = terminalApi()
  if (!api.available) throw new Error('终端只在桌面端可用')
  const session = await api.open({
    cwd: folder,
    cols: INITIAL_TERMINAL_COLS,
    rows: INITIAL_TERMINAL_ROWS,
  })
  useWindowStore.getState().openTab({
    id: `terminal:${session.id}`,
    kind: 'terminal',
    title: '终端',
    terminalId: session.id,
  })
}