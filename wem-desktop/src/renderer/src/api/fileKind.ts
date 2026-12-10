/**
 * 按扩展名分派：点开一个文件该看什么
 *
 * 代码类 = 现有 CodeMirror 语言包覆盖的那批扩展名（`cm6-languages.ts` 的映射表是
 * 名单的出处，两边要一起改）。`.wemd` 是笔记，交给编辑器；其余交给系统默认应用——
 * 预览器插件接进来之后会插在这条兜底之前。
 */

export type FileKind = 'note' | 'code' | 'external'

/** 语言包覆盖的扩展名 → cm6-languages 认的语言标识 */
const EXT_LANGUAGE: Record<string, string> = {
  ts: 'typescript', tsx: 'typescript', cts: 'typescript', mts: 'typescript',
  js: 'javascript', jsx: 'javascript', mjs: 'javascript', cjs: 'javascript',
  py: 'python',
  rs: 'rust',
  css: 'css', scss: 'css', less: 'css',
  html: 'html', htm: 'html',
  json: 'json', jsonc: 'json',
  md: 'markdown', mdx: 'markdown',
  java: 'java',
  c: 'c', h: 'c',
  cpp: 'cpp', cc: 'cpp', cxx: 'cpp', hpp: 'cpp',
  go: 'go',
  php: 'php',
  sql: 'sql',
  xml: 'xml',
  yaml: 'yaml', yml: 'yaml',
}

/** 没有扩展名但有语言包的文件（按文件名认） */
const NAME_LANGUAGE: Record<string, string> = {
  dockerfile: 'dockerfile',
  makefile: 'makefile',
  'cmakelists.txt': 'plaintext',
}

/** 文件名（含扩展名），兼容 Windows 与 Unix 分隔符 */
export function fileBaseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean)
  return parts[parts.length - 1] ?? path
}

/** 小写扩展名（不带点）；没有扩展名返回空串 */
export function fileExtension(path: string): string {
  const name = fileBaseName(path).toLowerCase()
  const dot = name.lastIndexOf('.')
  return dot <= 0 ? '' : name.slice(dot + 1)
}

/**
 * 点开它该干什么：笔记 → 编辑器，代码 → 代码预览，其余 → 系统默认应用。
 * `.wemd` 不管有没有对上知识库都算笔记（对不上的那一份会退化成原始内容预览）。
 */
export function fileKind(path: string): FileKind {
  const name = fileBaseName(path).toLowerCase()
  const extension = fileExtension(path)
  if (extension === 'wemd') return 'note'
  if (extension in EXT_LANGUAGE) return 'code'
  if (name in NAME_LANGUAGE) return 'code'
  return 'external'
}

/** 代码预览用的语言标识；不认识的就是 plaintext（CodeMirror 按纯文本渲染） */
export function languageFromPath(path: string): string {
  const name = fileBaseName(path).toLowerCase()
  if (name in NAME_LANGUAGE) return NAME_LANGUAGE[name]
  return EXT_LANGUAGE[fileExtension(path)] ?? 'plaintext'
}
