/**
 * 本地文件系统 —— 能力待 daemon 提供
 *
 * 旧实现走 preload 的 fs:readdir / fs:readFile / fs:stat（任意路径的读写）。
 * preload 白名单只留契约里的十项之后这条通道没了（docs/06-clients/desktop/
 * 02-implementation.md 的 IPC 通道表），文件读取要由 daemon 的 RPC 提供（第 6 步
 * 的代码文件浏览）。这里保留调用形状，真实能力接上之前一律显式报错——不静默
 * 返回空，那不是「没有文件」，是「还没接线」。
 */

import { wemBridge } from './wemBridge'
import type { WemBridge } from '../../../shared/ipcChannels'

export interface DirEntry {
  name: string
  path: string
  isDirectory: boolean
  isFile: boolean
}

export interface FileStat {
  size: number
  isFile: boolean
  isDirectory: boolean
  mtime: string
}

/** 桌面端（有 preload 白名单桥）才有下面这些位；纯浏览器调试没有 */
export function isElectron(): boolean {
  return wemBridge() !== null
}

function bridge(): WemBridge {
  const bridge = wemBridge()
  if (bridge === null) throw new Error('只在桌面端可用')
  return bridge
}

function notWired(what: string): Error {
  return new Error(
    `${what}还没接线：本地文件读写要走 daemon 的 RPC（docs/06-clients/desktop/02-implementation.md 第 6 步）`,
  )
}

export function readDir(_dirPath: string): Promise<DirEntry[]> {
  return Promise.reject(notWired('列目录'))
}

export function readFileContent(_filePath: string): Promise<string> {
  return Promise.reject(notWired('读文件'))
}

export function statFile(_filePath: string): Promise<FileStat> {
  return Promise.reject(notWired('看文件信息'))
}

/** 系统对话框选目录：只拿路径，不拿内容（契约通道 dialog.openPath） */
export function showOpenDialog(): Promise<string | null> {
  return bridge().dialog.openPath({ kind: 'directory' })
}

// ─── 语言检测 ──────────────────────────────────────────────────

const EXT_MAP: Record<string, string> = {
  ts: 'typescript', tsx: 'typescript',
  js: 'javascript', jsx: 'javascript', mjs: 'javascript',
  json: 'json',
  md: 'markdown', mdx: 'markdown',
  html: 'html', htm: 'html',
  css: 'css', scss: 'scss', less: 'less',
  py: 'python',
  rs: 'rust',
  go: 'go',
  java: 'java',
  sql: 'sql',
  yaml: 'yaml', yml: 'yaml',
  xml: 'xml',
  toml: 'ini',
  sh: 'shell', bash: 'shell',
  dockerfile: 'dockerfile',
  makefile: 'makefile',
  lua: 'lua',
  c: 'c', h: 'c',
  cpp: 'cpp', cc: 'cpp', cxx: 'cpp', hpp: 'cpp',
  rb: 'ruby',
  php: 'php',
  swift: 'swift',
  kt: 'kotlin',
  scala: 'scala',
  r: 'r',
}

export function languageFromPath(filePath: string): string {
  const name = filePath.split(/[\\/]/).pop() ?? ''
  const lower = name.toLowerCase()
  if (lower === 'dockerfile') return 'dockerfile'
  if (lower === 'makefile') return 'makefile'
  const ext = lower.split('.').pop() ?? ''
  return EXT_MAP[ext] ?? 'plaintext'
}

const BINARY_EXTS = new Set([
  'png', 'jpg', 'jpeg', 'gif', 'bmp', 'ico', 'svg', 'webp',
  'mp3', 'mp4', 'wav', 'avi', 'mov', 'mkv', 'flac', 'ogg',
  'zip', 'tar', 'gz', 'bz2', 'xz', '7z', 'rar',
  'pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx',
  'exe', 'dll', 'so', 'dylib', 'bin', 'dat',
  'woff', 'woff2', 'ttf', 'otf', 'eot',
])

export function isBinaryPath(filePath: string): boolean {
  const ext = filePath.split('.').pop()?.toLowerCase() ?? ''
  return BINARY_EXTS.has(ext)
}
