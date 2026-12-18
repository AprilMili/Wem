/**
 * 块树写回 Markdown（node --test 跑，不碰 DOM）：复制、剪切块走这里，智能粘贴要能把它读回来。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/types/knowledge'
import { blockToMarkdown, blocksToMarkdown } from './blockMarkdown.ts'
import { markdownToBlocks } from '../../block/markdownToBlocks.ts'

function node(type: BlockNodeView['type'], content: string, props: Record<string, unknown> = {}, children: BlockNodeView[] = []): BlockNodeView {
  return { id: `id-${type}`, type, content, props, children }
}

test('各块的 Markdown：标题、围栏、公式、表格、图片、分割线、引用', () => {
  assert.equal(blockToMarkdown(node('heading', '标题', { level: 2 })), '## 标题')
  assert.equal(blockToMarkdown(node('code_block', 'fn main() {}', { language: 'rust' })), '```rust\nfn main() {}\n```')
  assert.equal(blockToMarkdown(node('code_block', 'a', { language: 'text' })), '```\na\n```')
  assert.equal(blockToMarkdown(node('math_block', 'x^2')), '$$\nx^2\n$$')
  assert.equal(blockToMarkdown(node('thematic_break', '')), '---')
  assert.equal(blockToMarkdown(node('table', '| a |\n| --- |')), '| a |\n| --- |')
  assert.equal(blockToMarkdown({ ...node('image', ''), ref: 'assets/a.png' }), '![](assets/a.png)')
  assert.equal(
    blockToMarkdown(node('blockquote', '', {}, [node('paragraph', '一'), node('paragraph', '二')])),
    '> 一\n>\n> 二',
  )
})

test('代码正文里自己带围栏：写回去用更长的围栏，不会被提前闭合', () => {
  assert.equal(blockToMarkdown(node('code_block', '```\nx\n```')), '````\n```\nx\n```\n````')
})

test('嵌套列表：每层两个空格缩进，有序带起始号，任务项带复选框', () => {
  const tree = node('list', '', { ordered: false }, [
    node('list_item', '甲', { checked: false }, [
      node('list', '', { ordered: true, start: 3 }, [node('list_item', '子'), node('list_item', '孙')]),
    ]),
    node('list_item', '乙', { checked: true }),
  ])
  assert.equal(blockToMarkdown(tree), '- [ ] 甲\n  3. 子\n  4. 孙\n- [x] 乙')
})

/** 块的形状：去掉解析出来的偏移 ID，只留会写进协议的那几个键 */
function shape(blocks: BlockNodeView[]): unknown[] {
  return blocks.map((block) => ({
    type: block.type,
    ...(block.content === undefined ? {} : { content: block.content }),
    ...(block.ref === undefined ? {} : { ref: block.ref }),
    props: block.props,
    children: shape(block.children),
  }))
}

test('写出去再粘贴回来：嵌套列表、任务项、代码块的形状不变', () => {
  const blocks: BlockNodeView[] = [
    node('paragraph', '上文'),
    node('list', '', { ordered: false }, [
      node('list_item', '甲', {}, [node('list', '', { ordered: false }, [node('list_item', '子')])]),
      node('list_item', '乙', { checked: true }),
    ]),
    node('code_block', 'x = 1', { language: 'python' }),
  ]
  assert.deepEqual(shape(markdownToBlocks(blocksToMarkdown(blocks))), [
    { type: 'paragraph', content: '上文', props: {}, children: [] },
    {
      type: 'list',
      props: { ordered: false },
      children: [
        {
          type: 'list_item',
          content: '甲',
          props: {},
          children: [
            {
              type: 'list',
              props: { ordered: false },
              children: [{ type: 'list_item', content: '子', props: {}, children: [] }],
            },
          ],
        },
        { type: 'list_item', content: '乙', props: { checked: true }, children: [] },
      ],
    },
    { type: 'code_block', content: 'x = 1', props: { language: 'python' }, children: [] },
  ])
})
