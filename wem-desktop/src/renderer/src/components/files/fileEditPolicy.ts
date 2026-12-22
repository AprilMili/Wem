/**
 * 超过这个大小的文件不进编辑器，只给预览：整文件读写、每次按键的高亮与撤销在这个量级
 * 开始明显拖慢；再大就该交给系统编辑器
 */
export const EDIT_MAX_BYTES = 256 * 1024
export const EDIT_MAX_LINES = 4000

/** 判定要看的几个字段；fs.read 的返回结构上满足它（这里不 import api，单测跑在 node 里没有 DOM） */
export interface EditableFile {
  is_binary: boolean
  truncated: boolean
  size_bytes: bigint | number
  content: string
}

export interface EditLimit {
  editable: boolean
  /** 不可编辑的原因，给用户看的一句话；可编辑时为 null */
  reason: string | null
}

export function editLimit(file: EditableFile): EditLimit {
  if (file.is_binary) return { editable: false, reason: '二进制文件不能编辑' }
  if (file.truncated) return { editable: false, reason: '文件超过读取上限，只拿到了前一段，存回去会截断文件' }
  if (Number(file.size_bytes) > EDIT_MAX_BYTES) return { editable: false, reason: `文件超过 ${EDIT_MAX_BYTES / 1024} KB` }
  if (file.content.split('\n').length > EDIT_MAX_LINES) return { editable: false, reason: `文件超过 ${EDIT_MAX_LINES} 行` }
  return { editable: true, reason: null }
}
