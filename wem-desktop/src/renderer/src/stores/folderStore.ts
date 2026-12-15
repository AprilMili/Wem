/**
 * folderStore — 当前文件夹（本地目录）
 *
 * 「文件夹」= 本地文件夹，是 agent 的工作根（读文件 / 执行命令 /
 * apply_patch 的基础路径 + 权限安全边界）、工作台文件树的根。
 *
 * 它是**上下文的一份快照**：个人空间就是个人空间的数据路径，工作台是打开的那个文件夹。只有
 * contextStore 改它（切换上下文、改个人空间路径），自己不再持久化——重启时 contextStore 读回
 * 自己那份后再把它设回来。只关心「现在在哪个文件夹」的组件读它，不必认识上下文。
 */

import { create } from 'zustand'

interface FolderState {
  /** 当前文件夹目录的绝对路径（null = 还没有：个人空间没设路径，或工作台没选文件夹） */
  dir: string | null
}

interface FolderActions {
  setDir: (dir: string | null) => void
}

export type FolderStore = FolderState & FolderActions

export const useFolderStore = create<FolderStore>()((set) => ({
  dir: null,

  setDir: (dir) => set({ dir }),
}))
