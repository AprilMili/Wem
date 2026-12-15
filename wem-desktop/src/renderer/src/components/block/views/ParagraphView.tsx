import type { BlockNode } from '@/types/knowledge'
import { InlineText } from './InlineText'

export function ParagraphView({ block }: { block: BlockNode }) {
  return <InlineText as="div" className="wem-paragraph" markdown={block.content ?? ''} />
}
