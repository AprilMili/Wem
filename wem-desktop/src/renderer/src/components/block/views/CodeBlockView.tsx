/**
 * 代码块：能力决定实现。editing 时是 CodeMirror（编辑器的 CodeBlock，回调来自 EditableLayer），
 * 否则是一段 pre 加 highlight.js 的高亮。两边的框、头部和语言标签用同一组类名，长得一样。
 */
import { useMemo } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { CodeBlock } from '../../editor/blocks/CodeBlock'
import { getLanguageDisplayName } from '../../editor/blocks/codeblock/cm6-languages'
import { codeLanguage } from '../../editor/core/node'
import { useBlockTheme } from '../BlockTheme'
import type { BlockFeatures } from '../BlockView'
import { useEditableLayer } from '../EditableLayer'
import { highlightCode } from '../codeHighlight'

export function CodeBlockView({ block, features }: { block: BlockNodeView; features: BlockFeatures }) {
  const layer = useEditableLayer()
  if (!features.editing) return <StaticCodeBlock block={block} />
  if (!layer) throw new Error('代码块要可编辑，外面得有 EditableLayer')
  return (
    <CodeBlock
      block={block}
      readonly={layer.readonly}
      placeholder={layer.placeholder}
      onContentChange={layer.onContentChange}
      onAction={layer.onAction}
    />
  )
}

function StaticCodeBlock({ block }: { block: BlockNodeView }) {
  const theme = useBlockTheme()
  const language = codeLanguage(block)
  const html = useMemo(() => highlightCode(block.content ?? '', language), [block.content, language])
  return (
    <div className="wem-codeblock">
      <div className="wem-codeblock-header">
        <span className="wem-codeblock-lang-label">{getLanguageDisplayName(language)}</span>
      </div>
      <pre className={theme.codeWrap ? 'wem-codeblock-source wem-codeblock-wrap' : 'wem-codeblock-source'}>
        <code className={`hljs language-${language}`} dangerouslySetInnerHTML={{ __html: html }} />
      </pre>
    </div>
  )
}
