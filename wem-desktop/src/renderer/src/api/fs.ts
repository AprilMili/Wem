/**
 * 工作目录的文件视图 —— 全部走 daemon 的 fs.* RPC
 *
 * 渲染进程不碰本地文件系统（白名单里也没有）：路径边界与权限门都在 daemon 判
 * （fs.list / fs.read / fs.write，复用 read_file / write_file 工具那同一个权限引擎）。
 * 所以每个调用都要带工作文件夹的绝对路径——文件属于那个文件夹，不需要先有会话。
 *
 * 截断由 daemon 表达：目录一页 500 条、后面还有就给 has_more，文件给 truncated +
 * size_bytes + returned_bytes，二进制只给标记不给正文。界面必须把这几样如实显示出来，
 * 不许静默截断。写按版本：读到时的 version 原样交回，磁盘上那份变了就回 conflict，不覆盖。
 */

import type { DirectoryListing } from './generated/DirectoryListing'
import type { FileContent } from './generated/FileContent'
import type { FileWriteOutcome } from './generated/FileWriteOutcome'
import { rpcMethods } from './generated/rpcMethods'
import { wemBridge } from './wemBridge'
import { wsClient } from './ws'

export type { DirectoryEntry } from './generated/DirectoryEntry'
export type { DirectoryListing } from './generated/DirectoryListing'
export type { FileContent } from './generated/FileContent'
export type { FileWriteOutcome } from './generated/FileWriteOutcome'

/** 列一层目录。path 为空串 = 文件夹本身 */
export function listDir(folder: string, path = ''): Promise<DirectoryListing> {
  return call(rpcMethods.fs_list, { folder, path })
}

/**
 * 读一个文件。超过 daemon 的上限时 content 是前一段，truncated 为真。
 * version 是整段字节的内容指纹（blake3），保存时原样交回做版本检查
 */
export function readFile(folder: string, path: string): Promise<FileContent> {
  return call<FileContent>(rpcMethods.fs_read, { folder, path })
}

/**
 * 写一个文件。expected_version 是读到时的 version；null = 只许新建。
 * 成功与版本冲突都是正常返回（conflict 非空即冲突，带磁盘现状），错误只留给越界与 IO 失败
 */
export function writeFile(
  folder: string,
  path: string,
  content: string,
  expectedVersion: string | null,
): Promise<FileWriteOutcome> {
  // daemon 对 none 的字段是整个省略（serde skip_serializing_if），这里补成显式的 null，
  // 调用方只认「非 null 就是冲突」一种判法
  return call<FileWriteOutcome>(rpcMethods.fs_write, { folder, path, content, expected_version: expectedVersion }).then(
    (outcome) => ({ version: outcome.version ?? null, conflict: outcome.conflict ?? null }),
  )
}

/**
 * 诊断用（「路径在工作目录之外」查清后删）：失败时把参数原样记下来。
 * 这类报错最难查的是「客户端到底传了什么形态的字符串」，格式化过就看不出来。
 */
async function call<T>(method: string, params: Record<string, unknown>): Promise<T> {
  try {
    return await wsClient.rpc<T>(method, params)
  } catch (error) {
    // 写入的 content 可能很大，日志只记路径与版本，不记正文
    const rest: Record<string, unknown> = { ...params }
    delete rest['content']
    console.error(`[fs] ${method} 失败；参数原样：${JSON.stringify(rest)}；错误：${String(error)}`)
    throw error
  }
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
