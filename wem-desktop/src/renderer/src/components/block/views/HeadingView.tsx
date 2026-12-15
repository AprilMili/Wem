import type { BlockNode } from '@/types/knowledge'
import { headingLevel } from '../../editor/core/node'
import { InlineText } from './InlineText'

const TAGS = ['h1', 'h2', 'h3', 'h4', 'h5', 'h6'] as const

export function HeadingView({ block }: { block: BlockNode }) {
  const level = headingLevel(block)
  return (
    <InlineText as={TAGS[level - 1]} className={`wem-heading wem-heading-${level}`} markdown={block.content ?? ''} />
  )
}
