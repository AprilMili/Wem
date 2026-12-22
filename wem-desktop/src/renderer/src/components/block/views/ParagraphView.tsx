import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { InlineText } from './InlineText'

export function ParagraphView({ block }: { block: BlockNodeView }) {
  return <InlineText as="div" className="wem-paragraph" markdown={block.content ?? ''} />
}
