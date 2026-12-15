/**
 * 按扩展名分派：点开一个文件该看什么
 *
 * 只有两种：`.wemd` 是笔记，交给编辑器；其余全部进代码预览——语言由 Monaco 按扩展名自己认
 * （lib/monaco.ts 的 languageForPath），没有高亮也比点了文件跳出应用强。二进制、超大文件不在
 * 这一层判：预览读了内容自己判，只读 + 一句说明 +「用系统应用打开」的按钮，交不交给系统由用户点。
 * 文件名与扩展名的拆法在 lib/paths.ts（这里按相对路径带 .ts 引它：单测跑在 node --test 里，不认 @/ 别名）。
 */

import { fileExtension } from '../lib/paths.ts'

export type FileKind = 'note' | 'code'

/**
 * 点开它该干什么：笔记 → 编辑器，其余 → 代码预览。
 * `.wemd` 不管有没有对上知识库都算笔记（对不上的那一份会退化成原始内容预览）。
 */
export function fileKind(path: string): FileKind {
  return fileExtension(path) === 'wemd' ? 'note' : 'code'
}
