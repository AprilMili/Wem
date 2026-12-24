/**
 * 大全面板：当前文档的标题块按级别缩进列出来，点一项请编辑器停到那个块上。
 * 编号用的是编辑器正文里那套算法，也只在编辑器开了标题编号时才显示；高亮的是光标所在的那一节。
 */
import { useMemo } from 'react'
import { parseMarkdown, plainText } from '@/components/block/markdownToBlocks'
import { EditorTocContent, type TocItem } from './EditorTocContent'
import { headingLevel } from '@/components/editor/core/node'
import { goTo, useEditorSession } from '@/components/editor/core/session'
import { computeHeadingNumbers } from '@/components/editor/contexts/HeadingNumbering'
import { useSettingsStore } from '@/stores/settingsStore'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'

interface Outline {
  items: TocItem[]
  /** 光标所在的那一节的标题块；光标在第一个标题之前或是没打开文档时为空。 */
  activeId: string | undefined
}

// 每次按键树都是新数组，大纲跟着整篇重算：标题原文没变就不用再剥一遍记号。
// 上限 256 条：一篇的标题数加逐字打标题留下的前缀也远到不了，写满丢最老的，内存不随打字变长。
const headingTextCache = new Map<string, string>()
const HEADING_TEXT_CACHE_LIMIT = 256

/** 标题的正文存的是行内 Markdown，大纲里只要文字。剥记号的那份和对话渲染共用。 */
function headingText(markdown: string): string {
  const hit = headingTextCache.get(markdown)
  if (hit !== undefined) return hit
  const text = parseMarkdown(markdown)
    .children.map((node) => plainText(node))
    .join('')
    .replace(/\s+/g, ' ')
    .trim()
  if (headingTextCache.size >= HEADING_TEXT_CACHE_LIMIT) {
    const oldest = headingTextCache.keys().next().value
    if (oldest !== undefined) headingTextCache.delete(oldest)
  }
  headingTextCache.set(markdown, text)
  return text
}

/** 标题按出现顺序列成大纲；编号对整棵树算一次，子块接着上面的编号往下数。 */
function collectOutline(blocks: BlockNodeView[], focusBlockId: string | null, numbered: boolean): Outline {
  const outline: Outline = { items: [], activeId: undefined }
  const numbers = numbered ? computeHeadingNumbers(blocks) : null
  // section 是当前所在的标题块，往下传给子块
  const walk = (blocks: BlockNodeView[], section: string | undefined) => {
    for (const block of blocks) {
      const current = block.type === 'heading' ? block.id : section
      if (block.type === 'heading') {
        const number = numbers?.get(block.id)
        const text = headingText(block.content ?? '') || '（空标题）'
        outline.items.push({ id: block.id, level: headingLevel(block), text: number ? `${number} ${text}` : text })
      }
      if (block.id === focusBlockId) outline.activeId = current
      if (block.children.length > 0) walk(block.children, current)
    }
  }
  walk(blocks, undefined)
  return outline
}

export function OutlinePanel() {
  const docId = useEditorSession((s) => s.docId)
  const workspace = useEditorSession((s) => s.workspace)
  const filePath = useEditorSession((s) => s.filePath)
  const tree = useEditorSession((s) => s.tree)
  const focusBlockId = useEditorSession((s) => s.focusBlockId)
  const numbered = useSettingsStore((s) => s.settings.editor.headingNumbering)

  const { items, activeId } = useMemo(
    () => collectOutline(tree, focusBlockId, numbered),
    [tree, focusBlockId, numbered],
  )

  // 单文件没有句柄（workspace 是 null），但有文档 id 和路径：大纲照常
  if (!docId || (!workspace && !filePath)) {
    return <p className="px-3 py-4 text-center text-xs text-muted-foreground">没有打开的文档</p>
  }
  return <EditorTocContent items={items} activeHeadingId={activeId} onHeadingClick={(id) => goTo(workspace, docId, id)} />
}
