import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { InlineText } from './InlineText'

export function CalloutView({ block }: { block: BlockNodeView }) {
  const icon = typeof block.props.icon === 'string' ? block.props.icon : '💡'
  return (
    <div className="wem-callout">
      <span className="wem-callout-icon">{icon}</span>
      <InlineText as="div" className="wem-callout-body" markdown={block.content ?? ''} />
    </div>
  )
}