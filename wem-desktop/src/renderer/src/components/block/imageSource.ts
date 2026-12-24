/**
 * 图片块的 ref 变成能画出来的地址。两边的解析规则不同，渲染组件是同一个：
 * 笔记里的 ref 是文档包里的资源 ID，按工作空间和文档向 daemon 取；对话里的 ref 是网址，或者
 * 工作台文件夹里的路径（绝对的，或相对文件夹的）——本地文件由 daemon 按路径给字节
 * （GET /file?path=，打包版/开发版/浏览器自测台同一条路，渲染端不再出现 file://）。
 * 画不出来的明确说原因，不静默。
 */
import { fileUrl } from '@/api/fileUrl'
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
    return { kind: 'url', src: fileUrl(ref) }
  }
  const scheme = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(ref)
  if (scheme) return { kind: 'unsupported', reason: `不支持 ${scheme[1]}: 地址的图片` }
  if (base.dir === null) return { kind: 'unsupported', reason: '没有打开工作台文件夹，相对路径的图片找不到' }
  const path = resolveLocalPath(base.dir, ref)
  if (!isWithin(base.dir, path)) return { kind: 'unsupported', reason: '路径跑出了工作台文件夹' }
  return { kind: 'url', src: fileUrl(path) }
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
