/**
 * 把一棵块树写回 Markdown，是智能粘贴解析（markdownToBlocks.ts）的逆。
 *
 * 复制、剪切块走这里：整棵子树（含子列表、表格、代码、公式）写成 Markdown 进剪贴板，
 * 粘贴时照旧走智能粘贴切回块，嵌套就通了。行内格式原样留在正文里。
 */
import type { BlockNodeView } from '@/types/knowledge'
import { headingLevel } from './node.ts'

function fence(content: string, language: string): string {
  // 正文里自己带 ``` 时用更长的围栏，不然写回去会被提前闭合
  const longest = Math.max(2, ...(content.match(/`+/g) ?? []).map((run) => run.length))
  const mark = '`'.repeat(longest + 1)
  return `${mark}${language}\n${content}\n${mark}`
}

export function blockToMarkdown(block: BlockNodeView): string {
  switch (block.type) {
    case 'paragraph':
      return block.content ?? ''
    case 'heading':
      return `${'#'.repeat(headingLevel(block))} ${block.content ?? ''}`
    case 'code_block': {
      const language = typeof block.props.language === 'string' ? block.props.language : ''
      return fence(block.content ?? '', language === 'text' ? '' : language)
    }
    case 'math_block':
      return `$$\n${block.content ?? ''}\n$$`
    case 'thematic_break':
      return '---'
    case 'table':
      return block.content ?? ''
    case 'image': {
      const caption = typeof block.props.caption === 'string' ? block.props.caption : ''
      return `![${caption}](${block.ref ?? ''})`
    }
    case 'list':
      return listToMarkdown(block, 0)
    case 'list_item':
      return itemToMarkdown(block, '- ', 0)
    case 'blockquote':
    case 'callout': {
      const inner = block.children.length > 0 ? blocksToMarkdown(block.children) : (block.content ?? '')
      return inner
        .split('\n')
        .map((line) => (line === '' ? '>' : `> ${line}`))
        .join('\n')
    }
    default:
      return block.content ?? ''
  }
}

/** 几块用空行隔开（整条回复、多选复制的形状） */
export function blocksToMarkdown(blocks: BlockNodeView[]): string {
  return blocks.map(blockToMarkdown).join('\n\n')
}

function listToMarkdown(list: BlockNodeView, depth: number): string {
  const ordered = list.props.ordered === true
  const start = typeof list.props.start === 'number' ? list.props.start : 1
  return list.children
    .map((item, index) => itemToMarkdown(item, ordered ? `${start + index}. ` : '- ', depth))
    .join('\n')
}

function itemToMarkdown(item: BlockNodeView, marker: string, depth: number): string {
  const indent = '  '.repeat(depth)
  const check = typeof item.props.checked === 'boolean' ? `[${item.props.checked ? 'x' : ' '}] ` : ''
  const lines = [`${indent}${marker}${check}${item.content ?? ''}`]
  for (const child of item.children) {
    if (child.type === 'list') lines.push(listToMarkdown(child, depth + 1))
    else lines.push(blockToMarkdown(child).split('\n').map((line) => `${indent}  ${line}`).join('\n'))
  }
  return lines.join('\n')
}
