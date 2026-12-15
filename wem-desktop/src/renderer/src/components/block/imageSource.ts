/**
 * 图片块的 ref 变成能画出来的地址。两边的解析规则不同，渲染组件是同一个：
 * 笔记里的 ref 是文档包里的资源 ID，按工作空间和文档向 daemon 取；对话里的 ref 是网址，或者
 * 工作台文件夹里的路径（绝对的，或相对文件夹的）。画不出来的明确说原因，不静默。
 */
import { isWithin } from '../../lib/paths.ts'

export type ImageBase =
  | { kind: 'note'; assetUrl: (assetId: string) => string }
  | { kind: 'folder'; dir: string | null }

export type ImageSource =
  | { kind: 'url'; src: string }
  | { kind: 'unsupported'; reason: string }

export function resolveImageSource(ref: string | undefined, base: ImageBase): ImageSource {
  if (!ref) return { kind: 'unsupported', reason: '图片块没有地址' }
  if (/^https?:\/\//i.test(ref)) return { kind: 'url', src: ref }
  if (base.kind === 'note') return { kind: 'url', src: base.assetUrl(ref) }

  if (/^[a-zA-Z]:[\\/]/.test(ref) || ref.startsWith('/') || ref.startsWith('\\')) {
    return { kind: 'url', src: localFileUrl(ref) }
  }
  const scheme = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(ref)
  if (scheme) return { kind: 'unsupported', reason: `不支持 ${scheme[1]}: 地址的图片` }
  if (base.dir === null) return { kind: 'unsupported', reason: '没有打开工作台文件夹，相对路径的图片找不到' }
  const path = resolveLocalPath(base.dir, ref)
  if (!isWithin(base.dir, path)) return { kind: 'unsupported', reason: '路径跑出了工作台文件夹' }
  return { kind: 'url', src: localFileUrl(path) }
}

/** 相对路径按文件夹展开，. 和 .. 都认；根之上的 .. 停在根 */
export function resolveLocalPath(base: string, ref: string): string {
  const separator = base.includes('\\') ? '\\' : '/'
  const root = base.startsWith('/') ? '/' : ''
  const segments: string[] = []
  for (const part of `${base}/${ref}`.split(/[\\/]+/)) {
    if (part === '' || part === '.') continue
    if (part === '..') {
      // 盘符那一段是根，再往上也没有
      if (segments.length > 1 || (segments.length === 1 && !/^[a-zA-Z]:$/.test(segments[0]))) segments.pop()
      continue
    }
    segments.push(part)
  }
  return root + segments.join(separator)
}

/**
 * 本地文件给渲染页的地址。打包版的渲染页从 file:// 加载，Chromium 允许它再取本地的图片；
 * 开发版的渲染页是 http 源，Chromium 不许它加载本地资源，这时图片显示不出来。
 * 要两边都行，得由 daemon 按路径给字节，现在没有这个接口（只有文档包资源的 /assets）。
 */
export function localFileUrl(path: string): string {
  const slashed = path.replace(/\\/g, '/')
  if (slashed.startsWith('//')) return `file:${encodeURI(slashed)}`
  return `file://${slashed.startsWith('/') ? '' : '/'}${encodeURI(slashed)}`
}
