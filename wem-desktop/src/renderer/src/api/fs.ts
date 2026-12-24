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

import type { DirectoryListingView } from './generated/DirectoryListingView'
import type { FileContentView } from './generated/FileContentView'
import type { FileWriteOutcome } from './generated/FileWriteOutcome'
import type { FsChangeNotification } from './generated/FsChangeNotification'
import { rpcMethods, rpcNotifications } from './generated/rpcMethods'
import { wemBridge } from './wemBridge'
import { wsClient } from './wsClient'

export type { DirectoryEntryView } from './generated/DirectoryEntryView'
export type { DirectoryListingView } from './generated/DirectoryListingView'
export type { FileContentView } from './generated/FileContentView'
export type { FileWriteOutcome } from './generated/FileWriteOutcome'

/** 列一层目录。path 为空串 = 文件夹本身 */
export function listDir(folder: string, path = ''): Promise<DirectoryListingView> {
  return wsClient.rpc<DirectoryListingView>(rpcMethods.fs_list, { folder, path })
}

/**
 * 读一个文件。超过 daemon 的上限时 content 是前一段，truncated 为真。
 * version 是整段字节的内容指纹（blake3），保存时原样交回做版本检查
 */
export function readFile(folder: string, path: string): Promise<FileContentView> {
  return wsClient.rpc<FileContentView>(rpcMethods.fs_read, { folder, path })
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
  return wsClient
    .rpc<FileWriteOutcome>(rpcMethods.fs_write, { folder, path, content, expected_version: expectedVersion })
    .then((outcome) => ({ version: outcome.version ?? null, conflict: outcome.conflict ?? null }))
}

// ─── 新建 / 改名 / 删除（文件树与文档树共用） ─────────────────────

export type FsCreateKind = 'file' | 'folder'

/** 新建一个文件或文件夹；撞名、父目录不在由 daemon 按错误码点名。path 是绝对路径 */
export function createEntry(path: string, kind: FsCreateKind): Promise<{ path: string }> {
  return wsClient.rpc<{ path: string }>(rpcMethods.fs_create, { path, kind })
}

/** 改名或移动：newPath 是目标绝对路径；目标已存在不覆盖，越界拒绝 */
export function renameEntry(path: string, newPath: string): Promise<{ path: string }> {
  return wsClient.rpc<{ path: string }>(rpcMethods.fs_rename, { path, new_path: newPath })
}

/** 删除一个文件或文件夹（进系统回收站）；根与盘符根由 daemon 拒绝 */
export function deleteEntry(path: string): Promise<void> {
  return wsClient.rpc<Record<string, never>>(rpcMethods.fs_delete, { path }).then(() => undefined)
}

// ─── 变更推送 ────────────────────────────────────────────────────

/** 经 RPC 的文件操作广播：收到后刷新包含该路径的树；外部工具改盘靠刷新钮发现 */
export const FS_CHANGED = rpcNotifications.fs_changed
export type FsChangedNotification = FsChangeNotification

export function isFsChangedNotification(params: unknown): params is FsChangedNotification {
  if (typeof params !== 'object' || params === null) return false
  const { path, kind } = params as Record<string, unknown>
  return (
    typeof path === 'string' &&
    (kind === 'created' || kind === 'renamed' || kind === 'deleted')
  )
}

/** 桌面端（有 preload 白名单桥）才有下面这些位；纯浏览器调试没有 */
export function isElectron(): boolean {
  return wemBridge() !== null
}

/** 系统对话框选路径：file 选文件，directory 选目录；只拿路径，不拿内容（契约通道 dialog.openPath 的 kind） */
export function showOpenDialog(kind: 'file' | 'directory'): Promise<string | null> {
  const bridge = wemBridge()
  if (bridge === null) throw new Error('只在桌面端可用')
  return bridge.dialog.openPath({ kind })
}

/**
 * 用系统程序打开：preload 桥目前没有这条通道（docs/06-clients/desktop/05-editor.md），
 * 这里只认桥将来可能给的 shell.openPath；没桥就不画菜单项，不摆假按钮。
 */
interface ShellBridge {
  shell?: { openPath?: (path: string) => Promise<unknown> | unknown }
}

function shellOpenPath(): ((path: string) => Promise<unknown> | unknown) | null {
  const shell = (wemBridge() as unknown as ShellBridge | null)?.shell
  return typeof shell?.openPath === 'function' ? shell.openPath.bind(shell) : null
}

export function canOpenWithSystem(): boolean {
  return shellOpenPath() !== null
}

export function openWithSystem(path: string): void {
  const open = shellOpenPath()
  if (open === null) return
  void Promise.resolve(open(path)).catch(() => {})
}


