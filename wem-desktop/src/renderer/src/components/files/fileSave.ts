/**
 * 文件保存这一步 — Ctrl+S、底栏「保存」、「保留我的」都走它
 *
 * 只读锁（只读查看、截断、超限、二进制）在这里再拦一道：编辑器的 readOnly 选项与命令
 * 的 when 只是第一层，任何路径走到保存都不许把只拿到前一段的文件写回去。
 */

import { writeFile } from '@/api/fs'
import { useFileEditorStore } from '@/stores/fileEditorStore'

export interface SaveFileArgs {
  folder: string | null
  path: string
  /** 只读锁：只读查看或文件超过编辑上限（截断/大小/行数/二进制） */
  locked: boolean
  /** 传了 expected 就是「保留我的」：以冲突时的磁盘版本再写一次 */
  expected?: string | null
}

export type SaveResult =
  | { kind: 'blocked' }
  | { kind: 'conflict' }
  | { kind: 'failed' }
  | { kind: 'saved'; content: string }

export async function saveFile({ folder, path, locked, expected }: SaveFileArgs): Promise<SaveResult> {
  const current = useFileEditorStore.getState().sessions[path]
  if (locked || current === undefined || current.saving || folder === null) return { kind: 'blocked' }
  const store = useFileEditorStore.getState()
  store.saving(path)
  try {
    const outcome = await writeFile(
      folder,
      path,
      current.draft,
      expected === undefined ? current.baseVersion : expected,
    )
    if (outcome.conflict !== null) {
      store.conflicted(path, {
        currentVersion: outcome.conflict.current_version,
        disk: outcome.conflict.content,
      })
      return { kind: 'conflict' }
    }
    store.saved(path, outcome.version)
    return { kind: 'saved', content: current.draft }
  } catch (error) {
    store.failed(path, error instanceof Error ? error.message : String(error))
    return { kind: 'failed' }
  }
}