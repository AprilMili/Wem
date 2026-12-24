/**
 * 文件树拖动移动与相对路径的纯规则：源拖到文件夹行上算不算合法、目标路径是什么。
 * 同目录不动作、自身/子孙拒绝；真正不覆盖与越界仍由 daemon 判定。
 */

import { fileBaseName, isWithin, joinSegments, parentDir, relativeSegments, sameFolder } from '../../lib/paths.ts'

/** 文件树里拖动一个条目时 dataTransfer 带的数据类型，值是绝对路径 */
export const FILE_DRAG_TYPE = 'application/x-wem-file'

export type FileMoveCheck =
  | { ok: true; targetPath: string }
  | { ok: false; reason: string }

export function resolveFileMove(sourcePath: string, targetFolder: string): FileMoveCheck {
  if (sameFolder(sourcePath, targetFolder)) {
    return { ok: false, reason: '不能把文件夹移到它自己里面' }
  }
  if (isWithin(sourcePath, targetFolder)) {
    return { ok: false, reason: '不能把文件夹移到它自己的子目录里' }
  }
  if (sameFolder(parentDir(sourcePath), targetFolder)) {
    return { ok: false, reason: '已经在目标文件夹里' }
  }
  return { ok: true, targetPath: joinSegments(targetFolder, [fileBaseName(sourcePath)]) }
}

/** 复制相对路径 / 菜单里显示的相对写法：基准目录自己就是「.」 */
export function relativeDisplayPath(folder: string, path: string): string {
  const segments = relativeSegments(folder, path)
  if (segments === null) return path
  if (segments.length === 0) return '.'
  return segments.join(folder.includes('\\') ? '\\' : '/')
}