/**
 * Markdown → 块树（node --test 跑，不碰 DOM）
 *
 * 两件事：块树本身对不对；同一段文字，块树的结构和 ReactMarkdown 画出来的结构一致。
 * 后者是换掉 ReactMarkdown 的前提：二十段样例各算一份「结构轮廓」，两边必须一样。
 * 这些纯模块要在 node --test 里跑，它们之间的相对导入带 .ts 后缀（Node 的 ESM 不补扩展名）。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import type { BlockNodeView } from '@/types/knowledge'
import type { InlineNode } from '../editor/core/inlineMarkdown.ts'
import { inlineMarkdownToHtml, renderInlineHtml } from '../editor/core/inlineMarkdown.ts'
import { parseAlignment, parseCells } from '../editor/core/tableMarkdown.ts'
import { blockSource, inlineMarkdown, isMultiBlockMarkdown, markdownToBlocks, plainText, rootBlockOf } from './markdownToBlocks.ts'
import { inlineNodesFrom } from './inlineNodes.ts'

// ─── 块树 ────────────────────────────────────────────────────────

function types(blocks: BlockNodeView[]): string[] {
  return blocks.map((block) => block.type)
}

test('标题、代码、公式、分割线各成一块，正文和属性按协议放', () => {
  const blocks = markdownToBlocks('# 标题\n\n```rust\nfn main() {}\n```\n\n$$\nx^2\n$$\n\n---\n')
  assert.deepEqual(blocks, [
    { id: 'b0', type: 'heading', content: '标题', props: { level: 1 }, children: [] },
    { id: 'b6', type: 'code_block', content: 'fn main() {}', props: { language: 'rust' }, children: [] },
    { id: 'b32', type: 'math_block', content: 'x^2', props: {}, children: [] },
    { id: 'b43', type: 'thematic_break', props: {}, children: [] },
  ])
})

test('没写语言的代码块没有 language 属性', () => {
  assert.deepEqual(markdownToBlocks('```\nx\n```')[0].props, {})
})

test('列表：有序无序在属性里，每项的正文和嵌套的子块分开装', () => {
  const blocks = markdownToBlocks('- 一\n  - 嵌套\n- [x] 做了\n\n3. 第三\n4. 第四\n')
  const [bullet, ordered] = blocks
  assert.equal(bullet.type, 'list')
  assert.deepEqual(bullet.props, { ordered: false })
  assert.deepEqual(bullet.children.map((item) => [item.content, types(item.children), item.props]), [
    ['一', ['list'], {}],
    ['做了', [], { checked: true }],
  ])
  assert.equal(ordered.type, 'list')
  assert.deepEqual(ordered.props, { ordered: true, start: 3 })
  assert.deepEqual(ordered.children.map((item) => item.content), ['第三', '第四'])
})

test('三级嵌套列表：list 套 list_item 一层层往下，每层都是 list 块', () => {
  const [top] = markdownToBlocks('- a\n  - b\n    - c\n')
  const second = top.children[0].children[0]
  const third = second.children[0].children[0]
  assert.deepEqual(
    [top.type, top.children[0].type, second.type, second.children[0].type, third.type, third.children[0].type],
    ['list', 'list_item', 'list', 'list_item', 'list', 'list_item'],
  )
  assert.deepEqual([top.children[0].content, second.children[0].content, third.children[0].content], ['a', 'b', 'c'])
  assert.deepEqual(third.children[0].children, [])
})

test('引用的段落都在子块里：后端不许引用块自己带正文', () => {
  const [single, multi] = markdownToBlocks('> 一段\n\n> 两段\n>\n> 第二段\n')
  assert.equal(single.type, 'blockquote')
  assert.equal(single.content, undefined)
  assert.deepEqual(single.children.map((block) => [block.type, block.content]), [['paragraph', '一段']])
  assert.equal(multi.content, undefined)
  assert.deepEqual(multi.children.map((block) => [block.type, block.content]), [
    ['paragraph', '两段'],
    ['paragraph', '第二段'],
  ])
})

test('==高亮== 解析成 mark 节点，写回还是 ==高亮==，渲染和编辑器同一个 <mark>', () => {
  const [paragraph] = markdownToBlocks('前面 ==高亮== 后面\n')
  assert.equal(paragraph.content, '前面 ==高亮== 后面')
  assert.deepEqual(inlineNodesFrom(paragraph.content ?? ''), [
    { type: 'text', text: '前面 ' },
    { type: 'mark', children: [{ type: 'text', text: '高亮' }] },
    { type: 'text', text: ' 后面' },
  ])
  assert.equal(renderInlineHtml(inlineNodesFrom(paragraph.content ?? ''), 'anchor'), inlineMarkdownToHtml('前面 ==高亮== 后面'))
  assert.equal(renderInlineHtml(inlineNodesFrom('==高亮=='), 'anchor'), '<mark>高亮</mark>')
})

test('正文里的等号写回时转义，不会凑出一对高亮', () => {
  const [paragraph] = markdownToBlocks('a = b == c\n')
  assert.equal(inlineNodesFrom(paragraph.content ?? '').map((node) => node.text ?? '').join(''), 'a = b == c')
})

test('解析留下每块的源码和所属的顶层块：顶层块是自己，嵌套块是装它的那块', () => {
  const [paragraph, list] = markdownToBlocks('第一段\n\n- 项\n  - 子项\n')
  assert.equal(blockSource(paragraph), '第一段')
  assert.equal(blockSource(list), '- 项\n  - 子项')
  assert.equal(blockSource(list.children[0]), '- 项\n  - 子项')
  // 嵌套项的源码从它的 - 开始，不含缩进：mdast 的位置就这么给的
  assert.equal(blockSource(list.children[0].children[0]), '- 子项')
  assert.equal(rootBlockOf(paragraph), paragraph)
  assert.equal(rootBlockOf(list.children[0].children[0]), list)
  assert.equal(blockSource({ id: 'x', type: 'paragraph', props: {}, children: [] }), undefined)
})

test('表格整张写回 GFM 源码放在正文里，对齐跟着走', () => {
  const [table] = markdownToBlocks('| a | b |\n| :-- | --: |\n| 1 | 2 |\n')
  assert.equal(table.type, 'table')
  assert.deepEqual(parseCells(table.content ?? ''), [['a', 'b'], ['1', '2']])
  assert.deepEqual(parseAlignment(table.content ?? ''), ['left', 'right'])
})

test('一段只有一张图：变成图片块，地址不在白名单里的按段落留下', () => {
  const [image, unsafe] = markdownToBlocks('![图](https://example.com/a.png)\n\n![坏](javascript:alert(1))\n')
  assert.deepEqual([image.type, image.ref, image.props], ['image', 'https://example.com/a.png', { caption: '图' }])
  assert.deepEqual([unsafe.type, unsafe.content], ['paragraph', '![坏](javascript:alert\\(1\\))'])
})

test('行内格式写回行内 Markdown：粗体、代码、公式、链接都在', () => {
  const [paragraph] = markdownToBlocks('**粗**、`码`、$x$、[链](https://example.com)、~~删~~\n')
  assert.equal(paragraph.content, '**粗**、`码`、$x$、[链](https://example.com)、~~删~~')
})

test('块的 ID 是它在原文里的偏移：同一段文字解析多少次都一样，嵌套的用父块 ID 加序号', () => {
  const text = '第一段\n\n- 项\n  - 子项\n'
  const first = markdownToBlocks(text)
  assert.deepEqual(markdownToBlocks(text), first)
  assert.equal(first[0].id, 'b0')
  assert.equal(first[1].id, 'b5')
  assert.equal(first[1].children[0].id, 'b5-0')
  assert.equal(first[1].children[0].children[0].id, 'b5-0-0')
})

test('行内节点：白名单外的链接只剩文字，图片只剩替代文字，<br> 是换行', () => {
  assert.deepEqual(inlineNodesFrom('[链](https://a.b) [坏](javascript:x) ![图](https://a.b/c.png) a<br>b'), [
    { type: 'link', href: 'https://a.b', children: [{ type: 'text', text: '链' }] },
    { type: 'text', text: ' ' },
    { type: 'text', text: '坏' },
    { type: 'text', text: ' ' },
    { type: 'image', src: 'https://a.b/c.png', alt: '图' },
    { type: 'text', text: ' a' },
    { type: 'break' },
    { type: 'text', text: 'b' },
  ])
  assert.deepEqual(inlineNodesFrom(''), [])
})

test('没有结构的东西只剩文字', () => {
  assert.equal(
    plainText({ type: 'paragraph', children: [{ type: 'text', value: 'a' }, { type: 'image', url: 'u', alt: 'b' }] }),
    'ab',
  )
  assert.equal(inlineMarkdown([]), '')
})

// ─── 粘贴：什么时候拆块 ──────────────────────────────────────────

test('多块 Markdown 的判断：有块级结构才拆块，单段的留着走行内粘贴', () => {
  assert.equal(isMultiBlockMarkdown('| a | b |\n| --- | --- |\n| 1 | 2 |'), true, '表格是块')
  assert.equal(isMultiBlockMarkdown('- a\n- b'), true, '列表是块')
  assert.equal(isMultiBlockMarkdown('# 标题\n正文'), true, '标题是块')
  // 带竖线但没有分隔行：成不了表格，两段普通段落
  assert.equal(isMultiBlockMarkdown('| a | b |\n普通一行'), false)
  assert.equal(isMultiBlockMarkdown('a | b | c\nd | e'), false)
  assert.equal(isMultiBlockMarkdown('a\n\nb'), false, '两段之间的空行不算块级结构')
  // 单行不拆：粘贴一行 `# 标题` 是往当前块里写字，不是造一个标题块
  assert.equal(isMultiBlockMarkdown('# 标题'), false)
  assert.equal(isMultiBlockMarkdown('普通文字'), false)
})

test('容器块只带子块、不带正文：后端不许引用、列表、分割线自己有 content', () => {
  const blocks = markdownToBlocks('> 引用\n\n- 项\n\n---\n')
  assert.deepEqual(
    blocks.map((block) => [block.type, block.content]),
    [
      ['blockquote', undefined],
      ['list', undefined],
      ['thematic_break', undefined],
    ],
  )
  assert.equal(blocks[0].children[0].type, 'paragraph')
})

// ─── 与 ReactMarkdown 对照 ──────────────────────────────────────

const SAMPLES = [
  '# 一级标题\n\n正文一段。',
  '## 二级\n### 三级\n#### 四级\n##### 五级\n###### 六级',
  '第一段。\n\n第二段，带 **粗体**、*斜体*、`代码`、~~删除~~。',
  '看 [链接](https://example.com) 和 [坏链接](javascript:alert(1))。',
  '自动链接 https://example.com/x 结尾。',
  '- 一\n- 二\n- 三',
  '- 一\n  - 嵌套一\n  - 嵌套二\n- 二',
  '1. 一\n2. 二\n3. 三',
  '5. 五\n6. 六',
  '- [ ] 没做\n- [x] 做了',
  '- 松散一\n\n  第二段\n- 松散二',
  '> 一段引用',
  '> 多段引用\n>\n> 第二段',
  '| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |',
  '| 左 | 中 | 右 |\n| :-- | :-: | --: |\n| **粗** | `码` | [链](https://example.com) |',
  '```rust\nfn main() {}\n```',
  '```\n没有语言\n```',
  '---\n\n分隔线之后',
  '![只有图](https://example.com/a.png)',
  '行内 `code` 和 [链接](https://example.com) 混在**一段**里，结尾。',
]

test('二十段样例：块树的结构轮廓和 ReactMarkdown 画出来的一致', () => {
  for (const [index, text] of SAMPLES.entries()) {
    assert.deepEqual(outlineOfBlocks(markdownToBlocks(text)), outlineOfHtml(renderMarkdown(text)), `样例 ${index}:\n${text}`)
  }
})

function renderMarkdown(text: string): string {
  return renderToStaticMarkup(createElement(ReactMarkdown, { remarkPlugins: [remarkGfm] }, text))
}

// ─── 结构轮廓 ────────────────────────────────────────────────────

/**
 * 块树 → 事件序列。列表项的文字在它的嵌套列表之后出现，和 HTML 里 </li> 在最后一样；
 * 事件就是 h2:文字、p:文字、li:文字、ul:起始数、code:语言:源码、img:替代文字、hr 这些。
 */
function outlineOfBlocks(blocks: BlockNodeView[], out: string[] = []): string[] {
  for (const block of blocks) {
    switch (block.type) {
      case 'heading':
        out.push(`h${block.props.level}:${text(block.content)}`)
        break
      case 'paragraph':
        out.push(`p:${text(block.content)}`)
        break
      case 'code_block': {
        const language = typeof block.props.language === 'string' ? block.props.language : ''
        out.push(`code:${language}:${(block.content ?? '').trim()}`)
        break
      }
      case 'thematic_break':
        out.push('hr')
        break
      case 'image':
        out.push(`img:${block.props.caption ?? ''}`)
        break
      case 'list': {
        const tag = block.props.ordered ? 'ol' : 'ul'
        out.push(`${tag}:${block.props.start ?? 1}`)
        outlineOfBlocks(block.children, out)
        out.push(`/${tag}`)
        break
      }
      case 'list_item': {
        outlineOfBlocks(block.children.filter((child) => child.type !== 'paragraph'), out)
        const paragraphs = block.children.filter((child) => child.type === 'paragraph').map((child) => text(child.content))
        out.push(`li:${[text(block.content), ...paragraphs].filter(Boolean).join(' ')}`)
        break
      }
      case 'blockquote':
        out.push('blockquote')
        if (block.content !== undefined) out.push(`p:${text(block.content)}`)
        outlineOfBlocks(block.children, out)
        out.push('/blockquote')
        break
      case 'table': {
        out.push('table')
        const rows = tableCells(block.content ?? '')
        for (const [index, row] of rows.entries()) {
          out.push('tr')
          for (const cell of row) out.push(`${index === 0 ? 'th' : 'td'}:${text(cell)}`)
        }
        break
      }
      default:
        out.push(`p:${text(block.content)}`)
    }
  }
  return out
}

/** ReactMarkdown 的 HTML → 同一套事件。行内标签透明，文字落进最近的块 */
function outlineOfHtml(html: string): string[] {
  const out: string[] = []
  const stack: { tag: string; text: string; attr?: string }[] = []
  const append = (value: string) => {
    if (stack.length > 0) stack[stack.length - 1].text += value
  }
  for (const part of html.split(/(<[^>]+>)/)) {
    if (part.startsWith('</')) {
      const tag = part.slice(2, -1)
      // 行内标签（strong、a、del）没有自己的框，关掉时栈顶不是它，直接跳过
      if (stack.at(-1)?.tag !== tag) continue
      const frame = stack.pop()!
      const body = frame.text.trim().replace(/\s+/g, ' ')
      switch (tag) {
        case 'h1': case 'h2': case 'h3': case 'h4': case 'h5': case 'h6':
          out.push(`${tag}:${body}`)
          break
        case 'p':
          // 列表项里的段落并进列表项的文字；只有图的段落不单独出事件
          if (stack.at(-1)?.tag === 'li') stack[stack.length - 1].text += ' ' + frame.text
          else if (body) out.push(`p:${body}`)
          break
        case 'li':
          out.push(`li:${body}`)
          break
        case 'td': case 'th':
          out.push(`${tag}:${body}`)
          break
        case 'code':
          if (stack.at(-1)?.tag === 'pre') {
            out.push(`code:${/language-([^"\s]+)/.exec(frame.attr ?? '')?.[1] ?? ''}:${frame.text.trim()}`)
          } else {
            append(frame.text)
          }
          break
        case 'ul': case 'ol':
          out.push(`/${tag}`)
          break
        case 'blockquote':
          out.push('/blockquote')
          break
      }
      continue
    }
    if (part.startsWith('<')) {
      const tag = /^<(\w+)/.exec(part)?.[1] ?? ''
      const attr = part.slice(tag.length + 1, -1)
      switch (tag) {
        case 'img':
          out.push(`img:${/alt="([^"]*)"/.exec(attr)?.[1] ?? ''}`)
          break
        case 'hr':
          out.push('hr')
          break
        case 'br':
          append(' ')
          break
        case 'ul': case 'ol':
          out.push(`${tag}:${/start="(\d+)"/.exec(attr)?.[1] ?? '1'}`)
          stack.push({ tag, text: '' })
          break
        case 'table': case 'tr': case 'blockquote':
          out.push(tag)
          stack.push({ tag, text: '' })
          break
        case 'h1': case 'h2': case 'h3': case 'h4': case 'h5': case 'h6':
        case 'p': case 'li': case 'td': case 'th': case 'pre': case 'code':
          stack.push({ tag, text: '', attr })
          break
      }
      continue
    }
    append(decode(part))
  }
  return out
}

function decode(text: string): string {
  return text
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#x27;|&#39;/g, "'")
}

/** 行内 Markdown 的文字：格式去掉，图片留替代文字，换行算一个空格 */
function text(markdown: string | undefined): string {
  return plainOf(inlineNodesFrom(markdown ?? '')).trim().replace(/\s+/g, ' ')
}

function plainOf(nodes: InlineNode[]): string {
  return nodes
    .map((node) => (node.type === 'break' ? ' ' : node.type === 'image' ? node.alt ?? '' : (node.text ?? '') + plainOf(node.children ?? [])))
    .join('')
}

function tableCells(source: string): string[][] {
  return source
    .split('\n')
    .filter((line, index) => index !== 1 && line.trim())
    .map((line) => line.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((cell) => cell.trim()))
}
