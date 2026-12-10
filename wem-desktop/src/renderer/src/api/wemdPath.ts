/**
 * wemd 文件在磁盘上叫什么 —— 与 daemon 侧 naming.rs 同一条规则
 *
 * 文件树给的是磁盘路径，知识库给的是 doc_id + 标题 + 文件夹，要把「点这个文件」
 * 变成「打开那篇文档」只能按这条规则把标题还原成文件名。规则只有一份权威
 * （`wem-rs/crates/wem-knowledge/src/workspace/naming.rs`），改动要两边一起——
 * 对不上时界面会退化成「显示原始内容」，不会去猜另一篇。
 */

/** 标题里能当文件名的那一段最长这么多字符（Windows 260 字符路径的余量） */
const MAX_STEM_CHARS = 120

/** 文件名里不许用的字符：Windows 的限制最严，所有平台都守 */
const FORBIDDEN = new Set(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])

/** Windows 留给设备的名字（带不带扩展名都算，大小写不敏感） */
const DEVICE_NAMES = new Set([
  'CON', 'PRN', 'AUX', 'NUL',
  'COM1', 'COM2', 'COM3', 'COM4', 'COM5', 'COM6', 'COM7', 'COM8', 'COM9',
  'LPT1', 'LPT2', 'LPT3', 'LPT4', 'LPT5', 'LPT6', 'LPT7', 'LPT8', 'LPT9',
])

function trimDotsAndSpaces(text: string): string {
  return text.replace(/^[. ]+/, '').replace(/[. ]+$/, '')
}

function isDeviceName(stem: string): boolean {
  return DEVICE_NAMES.has(stem.toUpperCase())
}

/** 设备名后面加一个下划线：NUL.txt → NUL_.txt，NUL → NUL_ */
function escapeDeviceName(stem: string): string {
  const dot = stem.indexOf('.')
  if (dot > 0) {
    const head = stem.slice(0, dot)
    if (isDeviceName(head)) return `${head}_${stem.slice(dot)}`
  }
  return isDeviceName(stem) ? `${stem}_` : stem
}

/** 标题 → 文件名主干（不含 .wemd） */
export function wemdFileStem(title: string): string {
  let cleaned = ''
  for (const character of title) {
    // 控制字符与文件名禁用字符统一换成下划线
    cleaned += FORBIDDEN.has(character) || character.charCodeAt(0) < 0x20 ? '_' : character
  }
  const short = trimDotsAndSpaces(cleaned).slice(0, MAX_STEM_CHARS)
  const trimmed = trimDotsAndSpaces(short)
  if (trimmed === '' || /^_+$/.test(trimmed)) return '未命名'
  return escapeDeviceName(trimmed)
}

/** 标题 → 磁盘上的文件名 */
export function wemdFileName(title: string): string {
  return `${wemdFileStem(title)}.wemd`
}
