/**
 * 表格：能力决定实现。editing 时是编辑器的 TableBlock（每格一个 textarea，回调来自 EditableLayer），
 * 否则是纯 table。两边的格子都是表格块正文里的 GFM 源码拆出来的，同一份拆法（tableMarkdown）。
 */
import { useMemo, type CSSProperties } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { TableBlock } from '../../editor/blocks/TableBlock'
import { parseAlignment, parseCells, type ColumnAlign } from '../../editor/core/tableMarkdown'
import type { BlockFeatures } from '../BlockView'
import { useEditableLayer } from '../EditableLayer'
import { InlineText } from './InlineText'

const ALIGN: Record<ColumnAlign, CSSProperties['textAlign']> = { left: 'left', center: 'center', right: 'right', '': undefined }

export function TableView({ block, features }: { block: BlockNodeView; features: BlockFeatures }) {
  const layer = useEditableLayer()
  if (!features.editing) return <StaticTable block={block} />
  if (!layer) throw new Error('表格要可编辑，外面得有 EditableLayer')
  return <TableBlock block={block} readonly={layer.readonly} onContentChange={layer.onContentChange} onAction={layer.onAction} />
}

function StaticTable({ block }: { block: BlockNodeView }) {
  const source = block.content ?? ''
  const rows = useMemo(() => parseCells(source), [source])
  const aligns = useMemo(() => parseAlignment(source), [source])
  const style = (column: number) => (aligns[column] ? { textAlign: ALIGN[aligns[column]] } : undefined)

  return (
    <div className="wem-tableblock">
      <div className="wem-tableblock-wrapper">
        <table className="wem-tableblock-table">
          <thead>
            <tr>
              {(rows[0] ?? []).map((cell, column) => (
                <th key={column} className="wem-tableblock-header" style={style(column)}>
                  <InlineText as="span" markdown={cell} />
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.slice(1).map((row, index) => (
                <tr key={index}>
                  {row.map((cell, column) => (
                    <td key={column} style={style(column)}>
                      <InlineText as="span" markdown={cell} />
                    </td>
                  ))}
                </tr>
              ))}
          </tbody>
        </table>
      </div>
    </div>
  )
}