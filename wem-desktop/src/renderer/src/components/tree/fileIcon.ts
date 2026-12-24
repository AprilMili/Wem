/**
 * 树里条目的图标：文件夹开/合两态，文件按扩展名落到 lucide 文件图标。
 *
 * `.wemd` 与标签页的笔记图标一致（FileText）；其余按类型分到代码、文本/配置、JSON、
 * 图片、压缩包、终端脚本，认不出的一律 File。映射表只有这一份，两棵树都从这里取。
 */

import {
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileJson,
  FileTerminal,
  FileText,
  Folder,
  FolderOpen,
} from 'lucide-react'
import { fileExtension } from '../../lib/paths.ts'

export type FileIcon = typeof File

const CODE = new Set([
  'ts', 'tsx', 'js', 'jsx', 'mjs', 'cjs', 'rs', 'py', 'go', 'java', 'c', 'h', 'cc', 'cpp',
  'cxx', 'hpp', 'hh', 'cs', 'rb', 'php', 'swift', 'kt', 'kts', 'scala', 'css', 'scss',
  'less', 'html', 'htm', 'vue', 'svelte', 'sql', 'graphql', 'gql', 'proto',
])
const TEXT = new Set([
  'txt', 'md', 'markdown', 'mdx', 'rst', 'yml', 'yaml', 'toml', 'ini', 'cfg', 'conf',
  'env', 'properties', 'xml', 'csv', 'tsv', 'log', 'pdf',
])
const JSON = new Set(['json', 'jsonc', 'json5'])
const IMAGE = new Set([
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'avif', 'ico', 'tif', 'tiff',
  'heic', 'psd', 'ai',
])
const ARCHIVE = new Set(['zip', 'tar', 'gz', 'tgz', 'bz2', 'xz', '7z', 'rar', 'jar'])
const TERMINAL = new Set(['sh', 'bash', 'zsh', 'fish', 'ps1', 'bat', 'cmd'])

export function fileIconFor(pathOrName: string): FileIcon {
  const extension = fileExtension(pathOrName)
  if (extension === 'wemd') return FileText
  if (JSON.has(extension)) return FileJson
  if (ARCHIVE.has(extension)) return FileArchive
  if (TERMINAL.has(extension)) return FileTerminal
  if (IMAGE.has(extension)) return FileImage
  if (CODE.has(extension)) return FileCode
  if (TEXT.has(extension)) return FileText
  return File
}

export function folderIcon(expanded: boolean): FileIcon {
  return expanded ? FolderOpen : Folder
}