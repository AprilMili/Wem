/**
 * 图片块：ref 变成地址的规则在 imageSource（笔记按文档包，对话按工作台文件夹），这里只管画。
 * 画不出来的写明原因，不静默。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { ImageIcon } from 'lucide-react'
import { useBlockTheme } from '../BlockTheme'
import { resolveImageSource } from '../imageSource'

export function ImageView({ block }: { block: BlockNodeView }) {
  const { imageBase } = useBlockTheme()
  const source = resolveImageSource(block.ref, imageBase)
  const caption = typeof block.props.caption === 'string' ? block.props.caption : ''
  if (source.kind === 'unsupported') {
    return (
      <div className="wem-imageblock wem-imageblock-empty">
        <ImageIcon className="h-8 w-8 text-muted-foreground/40" />
        <span className="text-sm text-muted-foreground">{source.reason}</span>
      </div>
    )
  }
  return (
    <figure className="wem-imageblock">
      <div className="wem-imageblock-wrapper">
        <img className="wem-imageblock-img" src={source.src} alt={caption || '图片'} loading="lazy" />
      </div>
      {caption && <p className="wem-imageblock-caption visible">{caption}</p>}
    </figure>
  )
}
