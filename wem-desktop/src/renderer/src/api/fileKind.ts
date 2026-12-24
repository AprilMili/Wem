/**
 * 按扩展名分派：点开一个文件该看什么
 *
 * 四种：`.wemd` 是笔记，交给编辑器；Chromium 能解的图片进图片查看器；PDF 进 PDF 查看器；
 * 其余文本文件全部进代码预览——语言由 Monaco 按扩展名自己认（components/files/monaco.ts 的
 * languageForPath），没有高亮也开。二进制文件按扩展名判在打开之前（isBinaryPath）：文件树里置灰、
 * 不开标签——打不开就说打不开，不把用户交给别的程序；其余图片格式（tiff/heic/psd…）也留在那份名单里。
 * 超大文件不在这一层判：预览读了内容自己判（components/files/fileEditPolicy.ts），只读 + 一句说明。
 * 文件名与扩展名的拆法在 lib/paths.ts（这里按相对路径带 .ts 引它：单测跑在 node --test 里，不认 @/ 别名）。
 */

import { fileExtension } from '../lib/paths.ts'

export type FileKind = 'note' | 'code' | 'image' | 'pdf'

/** Chromium 直接能解的图片（走 <img>）；名单外的图片格式留在 BINARY_EXTENSIONS，打开前就拦下 */
const IMAGE_EXTENSIONS: ReadonlySet<string> = new Set([
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'avif', 'ico',
])

/**
 * 点开它该干什么：笔记 → 编辑器，图片 → 图片查看器，PDF → PDF 查看器，其余 → 代码预览。
 * `.wemd` 不管有没有对上知识库都算笔记（对不上的那一份会退化成原始内容预览）。
 */
export function fileKind(path: string): FileKind {
  const extension = fileExtension(path)
  if (extension === 'wemd') return 'note'
  if (extension === 'pdf') return 'pdf'
  if (IMAGE_EXTENSIONS.has(extension)) return 'image'
  return 'code'
}

/**
 * 按扩展名认打不开的二进制：其余图片格式（tiff/heic/psd…）、音视频、压缩包、可执行与库、字体、
 * Office、数据库、磁盘镜像。能查看的图片与 PDF 不在此列（fileKind 分出 image / pdf）。
 * 名单外的（含没扩展名的）一律当文本——daemon 的 fs.read 读了内容还会再判一次 is_binary，兜住名单漏掉的
 */
const BINARY_EXTENSIONS: ReadonlySet<string> = new Set([
  // 浏览器解不了的图片（png/jpg/gif/webp/svg/bmp/avif/ico 走查看器）
  'icns', 'tif', 'tiff', 'heic', 'psd', 'ai',
  // 音频、视频
  'mp3', 'wav', 'ogg', 'flac', 'm4a', 'aac', 'mp4', 'mov', 'avi', 'mkv', 'webm',
  // 压缩包
  'zip', 'tar', 'gz', 'tgz', 'bz2', 'xz', '7z', 'rar', 'jar',
  // 可执行文件与库
  'exe', 'dll', 'so', 'dylib', 'bin', 'class', 'o', 'a', 'lib', 'wasm',
  // 字体
  'ttf', 'otf', 'woff', 'woff2', 'eot',
  // 文档、表格、演示（PDF 走查看器）
  'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx',
  // 数据库、磁盘镜像
  'db', 'sqlite', 'sqlite3', 'iso', 'dmg', 'img',
])

export function isBinaryPath(path: string): boolean {
  return BINARY_EXTENSIONS.has(fileExtension(path))
}
