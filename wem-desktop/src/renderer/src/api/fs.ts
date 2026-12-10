/**
 * 工作目录的只读视图 —— 全部走 daemon 的 fs.* RPC
 *
 * 渲染进程不碰本地文件系统（白名单里也没有）：路径边界与权限门都在 daemon 的会话层
 * 判（fs.list / fs.read / fs.stat，复用 read_file 工具那同一个权限引擎）。所以每个
 * 调用都要带会话 id——文件属于会话的工作目录，不是「这台机器」。
 *
 * 截断由 daemon 表达：目录给 truncated，文件给 truncated + size_bytes + returned_bytes，
 * 二进制只给标记不给正文。界面必须把这三样如实显示出来，不许静默截断。
 */

import type { DirectoryListing } from './generated/DirectoryListing'
import type { FileContent } from './generated/FileContent'
import type { FileStat } from './generated/FileStat'
import { rpcMethods } from './generated/rpcMethods'
import { wemBridge } from './wemBridge'
import { wsClient } from './ws'

export type { DirectoryEntry } from './generated/DirectoryEntry'
export type { DirectoryListing } from './generated/DirectoryListing'
export type { FileContent } from './generated/FileContent'
export type { FileStat } from './generated/FileStat'

/** 列一层目录。path 为空串 = 会话的工作目录本身 */
export function listDir(sessionId: string, path = ''): Promise<DirectoryListing> {
  return wsClient.rpc<DirectoryListing>(rpcMethods.fs_list, { session_id: sessionId, path })
}

/** 读一个文件。超过 daemon 的上限时 content 是前一段，truncated 为真 */
export function readFile(sessionId: string, path: string): Promise<FileContent> {
  return wsClient.rpc<FileContent>(rpcMethods.fs_read, { session_id: sessionId, path })
}

/** 存在性、大小、修改时间、是文件还是目录 */
export function statFile(sessionId: string, path: string): Promise<FileStat> {
  return wsClient.rpc<FileStat>(rpcMethods.fs_stat, { session_id: sessionId, path })
}

/** 桌面端（有 preload 白名单桥）才有下面这些位；纯浏览器调试没有 */
export function isElectron(): boolean {
  return wemBridge() !== null
}

/** 系统对话框选目录：只拿路径，不拿内容（契约通道 dialog.openPath） */
export function showOpenDialog(): Promise<string | null> {
  const bridge = wemBridge()
  if (bridge === null) throw new Error('只在桌面端可用')
  return bridge.dialog.openPath({ kind: 'directory' })
}

/** 交给系统默认应用打开（通道 app.openExternal，主进程 shell.openPath） */
export function openExternally(path: string): Promise<void> {
  const bridge = wemBridge()
  if (bridge === null) return Promise.reject(new Error('只在桌面端可用'))
  return bridge.app.openExternal(path)
}

/** 在资源管理器里定位（通道 app.revealInFolder） */
export function revealInFolder(path: string): Promise<void> {
  const bridge = wemBridge()
  if (bridge === null) return Promise.reject(new Error('只在桌面端可用'))
  return bridge.app.revealInFolder(path)
}
