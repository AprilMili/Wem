/**
 * 长笔记场景用的三篇文档：纯文字 / 含代码块 / 含表格，各约两千块（顶层 ~1780，子块 ~220）。
 *
 * editor-perf.ts（开发服务器）和 perf-prod.ts（生产构建）量的是同一批文档，内容只在这里写一份，
 * 两边的数字才可以对着比。块的内容故意不短：段落带一句 60 多字的句子，代码块 11 行真代码，
 * 表格 4 列 6 行。ID 前缀按文档种类分开，三篇之间不撞。
 */
import type { Block } from './editor.ts'

export type LongDocKind = 'plain' | 'code' | 'table'

export const LONG_DOC_TARGET_BLOCKS = 2_000

export const LONG_DOC_TITLE: Record<LongDocKind, string> = {
  plain: '长笔记·纯文字',
  code: '长笔记·含代码块',
  table: '长笔记·含表格',
}

export const LONG_DOC_KINDS: readonly LongDocKind[] = ['plain', 'code', 'table']

const SENTENCES = [
  '知识库的块编辑器把一篇文档存成一棵块树，每个块有自己的类型、正文和属性，段落、标题、列表、代码块和表格都是块。',
  '打开文档时前端拿到整棵树和一个版本号，之后每一次改动先改本地的树，再按顺序发给后端，后端只做校验和落盘。',
  '滚动一篇几千块的笔记时，浏览器要为每一个进入视口的块做布局和绘制，代码块和表格比段落重得多，卡顿多半出在它们身上。',
  '输入法连打时每一次上屏都要把 contentEditable 里的 DOM 写回 markdown，再让 React 把整棵树重新对一遍，树的规模直接决定每一键的延迟。',
]

const CODE_LINES = [
  'export function findBlockById(tree: BlockNode[], blockId: string): BlockNode | null {',
  '  for (const block of tree) {',
  '    if (block.id === blockId) return block',
  '    const found = findBlockById(block.children, blockId)',
  '    if (found) return found',
  '  }',
  '  return null',
  '}',
  '',
  '// 长笔记里这一块重复一百多次，每一块都是一个 CodeMirror 实例',
  'const total = blocks.reduce((sum, block) => sum + 1 + countBlocks(block.children), 0)',
  'console.log(`blocks: ${total}`)',
]

export function composeLongDoc(kind: LongDocKind): { blocks: Block[]; paragraphIds: string[] } {
  const blocks: Block[] = []
  const paragraphIds: string[] = []
  let count = 0
  for (let index = 0; count < LONG_DOC_TARGET_BLOCKS; index++) {
    if (index % 40 === 21) {
      blocks.push({
        id: `${kind}l${index}`,
        type: 'list',
        props: { ordered: index % 80 === 21 },
        children: Array.from({ length: 5 }, (_, item) => ({
          id: `${kind}l${index}i${item}`,
          type: 'list_item',
          content: `列表 ${index} 的第 ${item + 1} 项，${SENTENCES[item % SENTENCES.length]}`,
        })),
      })
      count += 6
    } else if (index % 10 === 0) {
      blocks.push({
        id: `${kind}h${index}`,
        type: 'heading',
        content: `第 ${index / 10 + 1} 节 标题`,
        props: { level: ((index / 10) % 3) + 1 },
      })
      count += 1
    } else if (kind === 'code' && index % 10 === 5) {
      blocks.push({
        id: `${kind}c${index}`,
        type: 'code_block',
        content: CODE_LINES.join('\n'),
        props: { language: 'typescript' },
      })
      count += 1
    } else if (kind === 'table' && index % 20 === 15) {
      const rows = [
        ['列一', '列二', '列三', '列四'],
        ['---', '---', '---', '---'],
        ...Array.from({ length: 4 }, (_, row) => [`表 ${index} 行 ${row}`, '数据', '数据', '数据']),
      ]
      blocks.push({ id: `${kind}t${index}`, type: 'table', content: rows.map((row) => `| ${row.join(' | ')} |`).join('\n') })
      count += 1
    } else {
      blocks.push({ id: `${kind}p${index}`, type: 'paragraph', content: `第 ${index} 段：${SENTENCES[index % SENTENCES.length]}` })
      paragraphIds.push(`${kind}p${index}`)
      count += 1
    }
  }
  return { blocks, paragraphIds }
}