/**
 * 属性面板：光标所在块的类型、ID、属性与正文摘要。
 *
 * 数据源是编辑器写进 session 的那棵树——它就是屏幕上正在显示的这份，与 blocks.lookup
 * 对同一次打开返回的内容一致，但不为此多发一次 RPC。blocks.lookup 留给「不在当前
 * 打开的文档里」的块（例如反链跳过去的引用块）。
 */

import { useMemo } from 'react'
import { findBlockById } from '@/components/editor/core/BlockOperations'
import { headingLevel } from '@/components/editor/core/node'
import { useEditorSession } from '@/components/editor/core/session'
import type { BlockNode } from '@/types/knowledge'

const HINT = 'px-3 py-4 text-center text-xs text-muted-foreground'
/** 正文摘要的长度：属性面板是看结构的地方，不是读全文的地方 */
const SUMMARY_CHARS = 120

function typeLabel(block: BlockNode): string {
  if (block.type === 'heading') return `heading · ${headingLevel(block)} 级`
  if (block.type === 'list') return `list · ${block.props['ordered'] === true ? '有序' : '无序'}`
  if (block.type === 'list_item') return 'list_item'
  return block.type
}

/** 属性值可能是对象或数组：按 JSON 摆出来，别显示 [object Object] */
function formatProps(props: Record<string, unknown>): string[] {
  return Object.entries(props).map(([key, value]) => {
    const text = typeof value === 'string' ? value : JSON.stringify(value)
    return `${key}: ${text}`
  })
}

function Row({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex gap-2 py-0.5">
      <dt className="w-12 shrink-0 text-muted-foreground">{label}</dt>
      <dd className={`min-w-0 flex-1 break-all ${mono ? 'font-mono' : ''}`} title={value}>
        {value}
      </dd>
    </div>
  )
}

export function PropertiesPanel() {
  const docId = useEditorSession((s) => s.docId)
  const tree = useEditorSession((s) => s.tree)
  const focusBlockId = useEditorSession((s) => s.focusBlockId)

  const block = useMemo(
    () => (focusBlockId === null ? null : findBlockById(tree, focusBlockId)),
    [tree, focusBlockId],
  )

  if (!docId) return <p className={HINT}>没有打开的文档</p>
  if (block === null) return <p className={HINT}>点文档里的一个块，看它的类型、ID 与属性</p>

  const props = formatProps(block.props)
  const content = (block.content ?? '').replace(/\s+/g, ' ').trim()

  return (
    <dl className="px-2 py-1 text-[11px] text-foreground">
      <Row label="类型" value={typeLabel(block)} />
      <Row label="ID" value={block.id} mono />
      {block.ref && <Row label="引用" value={block.ref} mono />}
      {content !== '' && (
        <Row
          label="正文"
          value={content.length > SUMMARY_CHARS ? `${content.slice(0, SUMMARY_CHARS)}…` : content}
        />
      )}
      {props.length > 0 && (
        <div className="py-0.5">
          <dt className="text-muted-foreground">属性</dt>
          <dd className="mt-0.5 space-y-0.5">
            {props.map((line) => (
              <p key={line} className="break-all font-mono text-muted-foreground" title={line}>
                {line}
              </p>
            ))}
          </dd>
        </div>
      )}
      <Row label="子块" value={String(block.children.length)} />
    </dl>
  )
}