/**
 * 路径的客户端判断：只用来挑界面怎么画，不作安全边界——越界的最终判定在 daemon
 * （wem_layout 的 contained_path）。两边按同一套形态归一：去掉 `\\?\` 前缀、分隔符不分
 * 方向、Windows 不分大小写。文件名、扩展名、面包屑要的拆段与拼回也在这里：拆的时候保留原样大小写。
 */

/** 路径拆成段：去掉 `\\?\` 前缀与空段，大小写原样 */
function segments(path: string): string[] {
  return path
    .replace(/^\\\\[?.]\\/, '')
    .split(/[\\/]+/)
    .filter((part) => part !== '')
}

/** 比较用的段：小写 */
function parts(path: string): string[] {
  return segments(path).map((part) => part.toLowerCase())
}

/** 文件是否落在文件夹之内（或就是它本身）。文件夹没打开是 false */
export function isWithin(folder: string | null, file: string): boolean {
  if (folder === null) return false
  const base = parts(folder)
  const target = parts(file)
  return base.length <= target.length && base.every((part, index) => part === target[index])
}

/** 文件所在的文件夹（绝对路径去掉最后一段）。盘符根补回分隔符，`C:` 单独一个是盘符相对路径 */
export function parentDir(file: string): string {
  const cut = file.slice(0, Math.max(file.lastIndexOf('\\'), file.lastIndexOf('/')))
  return /^[a-zA-Z]:$/.test(cut) ? `${cut}\\` : cut
}

/** 文件相对文件夹的每一段：目录在前、文件名在最后；文件不在文件夹里返回 null */
export function relativeSegments(folder: string, file: string): string[] | null {
  if (!isWithin(folder, file)) return null
  return segments(file).slice(segments(folder).length)
}

/** 两个路径说的是不是同一个文件夹：按路径段比，Windows 不分大小写、两种分隔符都认 */
export function sameFolder(a: string, b: string): boolean {
  return relativeSegments(a, b)?.length === 0
}

/** 把几段接回基准路径后面，用基准路径自己那种分隔符 */
export function joinSegments(base: string, tail: string[]): string {
  const separator = base.includes('\\') ? '\\' : '/'
  return [base.replace(/[\\/]+$/, ''), ...tail].join(separator)
}

/** 路径的最后一段（文件名或目录名），两种分隔符都认 */
export function fileBaseName(path: string): string {
  const parts = segments(path)
  return parts[parts.length - 1] ?? path
}

/**
 * 是不是绝对路径的写法：盘符根（C:\ / C:/）、UNC（\\server\share）或 POSIX 根（/home/…）。
 * 只用在界面校验（个人空间路径先拦下相对路径再去调用 daemon），最终边界仍在 daemon。
 */
export function isAbsolutePath(path: string): boolean {
  const trimmed = path.trim()
  return /^[a-zA-Z]:[\\/]/.test(trimmed) || /^\\\\[^\\/]+[\\/][^\\/]+/.test(trimmed) || trimmed.startsWith('/')
}

/** 小写的扩展名（不带点）；没有扩展名返回空串。点开头的文件名（.gitignore）不算有扩展名 */
export function fileExtension(path: string): string {
  const name = fileBaseName(path).toLowerCase()
  const dot = name.lastIndexOf('.')
  return dot <= 0 ? '' : name.slice(dot + 1)
}