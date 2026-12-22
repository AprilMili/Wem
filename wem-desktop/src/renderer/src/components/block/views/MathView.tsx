/** 块级公式：KaTeX 挂上 DOM 之后画，和编辑器的公式块同一个画法 */
import { useEffect, useRef } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { renderDisplayMath } from '../../editor/core/InlineParser'

export function MathView({ block }: { block: BlockNodeView }) {
  const ref = useRef<HTMLDivElement>(null)
  const source = block.content ?? ''

  useEffect(() => {
    if (ref.current) renderDisplayMath(ref.current, source)
  }, [source])

  return (
    <div className="wem-mathblock wem-mathblock-static">
      <div ref={ref} className="wem-mathblock-render" />
    </div>
  )
}