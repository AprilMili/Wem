/**
 * 编辑命令（node --test 跑）：每个命令改出什么树、排哪几步落盘、光标落到哪。
 *
 * Commands.ts 碰 DOM 的地方（光标、可编辑元素）和后端接口由 src/renderer/test/editorHarness.ts 换成替身并记下来，
 * 源码本身一行不改。这里钉的是现在的行为；docs/04-knowledge/03-editing.md 第七节写的是「应该」，
 * 两边不一样的地方在测试名里写着现状。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { EditorHarness } from '../../../../test/editorHarness.ts'
import { flattenTree } from './BlockOperations.ts'

// 钩子挂上之后才能加载这些：它们的导入按打包器的规矩写，Node 自己认不了
const {
  executeAddBlockAfter,
  executeConvertBlock,
  executeDelete,
  executeDeleteListItem,
  executeDeleteRange,
  executeDuplicate,
  executeExitCodeBlock,
  executeExitList,
  executeFocusNext,
  executeFocusPrevious,
  executeIndentListItem,
  executeMerge,
  executeMergeNext,
  executeMove,
  executeMoveVertical,
  executeOutdentListItem,
  executeSplit,
  executeToggleListType,
  executeUpdateBlock,
  runEditorCommand,
} = await import('./Commands.ts')
const { executeSmartPaste } = await import('./smartPaste.ts')
const { UndoStack } = await import('./undo/UndoStack.ts')

function p(id: string, content = '', children: BlockNodeView[] = []): BlockNodeView {
  return { id, type: 'paragraph', content, props: {}, children }
}

function item(id: string, content = '', children: BlockNodeView[] = [], props: Record<string, unknown> = {}): BlockNodeView {
  return { id, type: 'list_item', content, props, children }
}

function list(id: string, children: BlockNodeView[], ordered = false): BlockNodeView {
  return { id, type: 'list', props: { ordered }, children }
}

function heading(id: string, content: string, level = 1): BlockNodeView {
  return { id, type: 'heading', content, props: { level }, children: [] }
}

function code(id: string, content: string): BlockNodeView {
  return { id, type: 'code_block', content, props: { language: 'plaintext' }, children: [] }
}

function rule(id: string): BlockNodeView {
  return { id, type: 'thematic_break', props: {}, children: [] }
}

/** 命令最后放的光标落在哪个块：新建块的 ID 是随机的，只能从这里拿 */
function focused(h: EditorHarness): string {
  const last = h.focus.at(-1)
  assert.ok(last, '命令没有放光标')
  return last.blockId
}

/** 一棵子树里的全部 ID，先序 */
function idsOf(block: BlockNodeView): string[] {
  return flattenTree([block]).map((node) => node.id)
}

/** 抹掉 ID 的子树：比形状用 */
function withoutIds(block: BlockNodeView): BlockNodeView {
  return { ...block, id: '', children: block.children.map(withoutIds) }
}

// ─── 回车 ───

test('段中回车：当前块留前半，新段落装后半排在它后面；先发改正文、再发插块', () => {
  const h = new EditorHarness([p('p1', '前后'), p('p2', '二')], { blockId: 'p1', offset: 1 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p1', '前'), p(fresh, '后'), p('p2', '二')])
  assert.deepEqual(h.commits, [
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '前' } } },
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'p1' }, block: p(fresh, '后') } },
  ])
  assert.deepEqual(h.synced, [{ blockId: 'p1', content: '前' }])
  assert.deepEqual(h.focus, [{ blockId: fresh, offset: 0, soon: true }])
})

test('段末回车：正文没变就不发更新，只插一个空段落', () => {
  const h = new EditorHarness([p('p1', '正文')], { blockId: 'p1', offset: 2 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p1', '正文'), p(fresh)])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'p1' }, block: p(fresh) } },
  ])
})

test('段末回车时正文还没发出去：正文和树里的一样也发更新，后端还没有这份', () => {
  const h = new EditorHarness([p('p1', '正文')], { blockId: 'p1', offset: 2 }, ['p1'])
  executeSplit(h.ctx)
  assert.deepEqual(h.taken, ['p1'])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:p1', `insert:${focused(h)}`])
})

test('标题里回车：标题留前半，新起的是它下面的一个段落，不带标题的属性', () => {
  const h = new EditorHarness([heading('h1', '一二三', 2), p('p2')], { blockId: 'h1', offset: 1 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [heading('h1', '一', 2), p(fresh, '二三'), p('p2')])
  assert.deepEqual(h.commits, [
    { label: 'update:h1', step: { method: 'updateBlock', blockId: 'h1', change: { content: '一' } } },
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'h1' }, block: p(fresh, '二三') } },
  ])
})

test('标题最前面回车：标题不动，在它上面起一个空段落，只发一步插入', () => {
  const h = new EditorHarness([heading('h1', '一二'), p('p2')], { blockId: 'h1', offset: 0 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p(fresh), heading('h1', '一二'), p('p2')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, before: 'h1' }, block: p(fresh) } },
  ])
  assert.deepEqual(h.synced, [])
})

test('列表项末尾回车：起新的一项排在后面，属性跟着原来的一项，勾选不带过去', () => {
  const h = new EditorHarness([list('L', [item('a', '甲', [], { checked: true }), item('b', '乙')]), p('p2')], {
    blockId: 'a',
    offset: 1,
  })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('L', [item('a', '甲', [], { checked: true }), item(fresh), item('b', '乙')]), p('p2')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: 'L', after: 'a' }, block: item(fresh) } },
  ])
})

test('列表项中间回车也拆成两项：前半留这项，后半进新的一项', () => {
  const h = new EditorHarness([list('L', [item('a', '甲乙')])], { blockId: 'a', offset: 1 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('L', [item('a', '甲'), item(fresh, '乙')])])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:a', `insert:${fresh}`])
})

test('空的列表项回车：结束列表——删掉这一项，段落落在列表后面', () => {
  const h = new EditorHarness([p('p0', '上文'), list('L', [item('a', '甲'), item('b'), item('c', '丙')]), p('p3', '下文')], {
    blockId: 'b',
    offset: 0,
  })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p0', '上文'), list('L', [item('a', '甲'), item('c', '丙')]), p(fresh), p('p3', '下文')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh) } },
    { label: 'delete:b', step: { method: 'deleteBlock', blockId: 'b' } },
  ])
  assert.deepEqual(h.cancelled, ['b'])
  assert.deepEqual(h.focus, [{ blockId: fresh, offset: 0, soon: true }])
})

test('空的列表项回车而列表只有它一项：整个列表换成段落，占列表原来的位置', () => {
  const h = new EditorHarness([p('p0', '上文'), list('L', [item('a')]), p('p2')], { blockId: 'a', offset: 0 })
  executeSplit(h.ctx)
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p0', '上文'), p(fresh), p('p2')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh) } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
  // 列表是文档第一块：段落还是排在列表后面
  const first = new EditorHarness([list('L', [item('a')]), p('p2')], { blockId: 'a', offset: 0 })
  executeSplit(first.ctx)
  const second = focused(first)
  assert.deepEqual(first.tree, [p(second), p('p2')])
  assert.deepEqual(first.commits, [
    { label: `insert:${second}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(second) } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
})

test('直接结束列表：项带着正文变成段落，落在列表后面；列表是父块里唯一的块也落在最后；不是列表项就不动', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')]), p('p2', '下文')])
  executeExitList(h.ctx, 'a')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('L', [item('b', '乙')]), p(fresh, '甲'), p('p2', '下文')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh, '甲') } },
    { label: 'delete:a', step: { method: 'deleteBlock', blockId: 'a' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: fresh, offset: 1, soon: true }])
  const only = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')])])
  executeExitList(only.ctx, 'a')
  const freshOnly = focused(only)
  assert.deepEqual(only.tree, [list('L', [item('b', '乙')]), p(freshOnly, '甲')])
  assert.deepEqual(only.commits[0]?.step, { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(freshOnly, '甲') })
  const noop = new EditorHarness([p('p1')])
  executeExitList(noop.ctx, 'p1')
  assert.deepEqual(noop.commits, [])
})

test('结束列表的项带着子列表：子列表挪到新段落后面，不能跟着这一项一起没', () => {
  const sub = list('sub', [item('x', '子')])
  const h = new EditorHarness([p('p0', '上文'), list('L', [item('a', '甲', [sub]), item('b', '乙')]), p('p2', '下文')])
  executeExitList(h.ctx, 'a')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p0', '上文'), list('L', [item('b', '乙')]), p(fresh, '甲'), list('sub', [item('x', '子')]), p('p2', '下文')])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh, '甲') } },
    { label: 'move:sub', step: { method: 'moveBlock', blockId: 'sub', to: { parent: undefined, after: fresh } } },
    { label: 'delete:a', step: { method: 'deleteBlock', blockId: 'a' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: fresh, offset: 1, soon: true }])
  // 嵌套在列表项里的列表退出：段落和子列表都落在那个外层项下面
  const inner = list('inner', [item('x', '子')])
  const nested = new EditorHarness([list('L', [item('a', '甲', [list('sub', [item('y', '乙', [inner])])])])])
  executeExitList(nested.ctx, 'y')
  const lifted = focused(nested)
  // y 是 sub 里唯一的一项：sub 跟着一起删
  assert.deepEqual(nested.tree, [list('L', [item('a', '甲', [p(lifted, '乙'), list('inner', [item('x', '子')])])])])
  assert.deepEqual(nested.commits, [
    { label: `insert:${lifted}`, step: { method: 'insertBlock', at: { parent: 'a', after: 'sub' }, block: p(lifted, '乙') } },
    { label: 'move:inner', step: { method: 'moveBlock', blockId: 'inner', to: { parent: 'a', after: lifted } } },
    { label: 'delete:sub', step: { method: 'deleteBlock', blockId: 'sub' } },
  ])
})

// ─── 退格、Delete：把两个块并成一个 ───

test('段首退格：并进前一段落，正文接在后面，光标停在拼接处', () => {
  const h = new EditorHarness([p('p1', '前'), p('p2', '后'), p('p3')], { blockId: 'p2', offset: 0 })
  executeMerge(h.ctx, 'p2')
  assert.deepEqual(h.tree, [p('p1', '前后'), p('p3')])
  assert.deepEqual(h.commits, [
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '前后' } } },
    { label: 'delete:p2', step: { method: 'deleteBlock', blockId: 'p2' } },
  ])
  assert.deepEqual(h.synced, [{ blockId: 'p1', content: '前后' }])
  assert.deepEqual(h.cancelled, ['p1', 'p2'])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 1, soon: false }])
})

test('前一块是标题也拼：标题留着，类型和级别不变', () => {
  const h = new EditorHarness([heading('h1', '标', 2), p('p2', '文')])
  executeMerge(h.ctx, 'p2')
  assert.deepEqual(h.tree, [heading('h1', '标文', 2)])
  assert.deepEqual(h.focus, [{ blockId: 'h1', offset: 1, soon: false }])
})

test('前一块不是文本块：只把光标移过去，树和落盘都不动；文档第一块没有前一块，什么都不做', () => {
  const h = new EditorHarness([rule('r1'), code('c1', 'x'), p('p2', '文')])
  executeMerge(h.ctx, 'p2')
  assert.deepEqual(h.tree, [rule('r1'), code('c1', 'x'), p('p2', '文')])
  assert.deepEqual(h.commits, [])
  assert.deepEqual(h.focus, [{ blockId: 'c1', offset: 1, soon: false }])
  const first = new EditorHarness([p('p1', '一')])
  executeMerge(first.ctx, 'p1')
  assert.deepEqual(first.tree, [p('p1', '一')])
  assert.deepEqual(first.focus, [])
  assert.deepEqual(first.commits, [])
})

test('列表项退格并进上面的段落：列表只有它一项时整个列表一起删', () => {
  const h = new EditorHarness([p('p1', '上文'), list('L', [item('a', '甲')]), p('p2')])
  executeMerge(h.ctx, 'a')
  assert.deepEqual(h.tree, [p('p1', '上文甲'), p('p2')])
  assert.deepEqual(h.commits, [
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '上文甲' } } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 2, soon: false }])
})

test('列表项退格并进前一项：列表里还有别的项，只删这一项', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙')])])
  executeMerge(h.ctx, 'b')
  assert.deepEqual(h.tree, [list('L', [item('a', '甲乙'), item('c', '丙')])])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:a', 'delete:b'])
  assert.deepEqual(h.focus, [{ blockId: 'a', offset: 1, soon: false }])
})

test('带着子列表的项退格并进前一项：子列表挂到前一项下面，不能跟着丢', () => {
  const sub = list('sub', [item('x', '子')])
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙', [sub])])])
  executeMerge(h.ctx, 'b')
  assert.deepEqual(h.tree, [list('L', [item('a', '甲乙', [list('sub', [item('x', '子')])])])])
  assert.deepEqual(h.commits, [
    { label: 'insert:sub', step: { method: 'insertBlock', at: { parent: 'a' }, block: sub } },
    { label: 'update:a', step: { method: 'updateBlock', blockId: 'a', change: { content: '甲乙' } } },
    { label: 'delete:b', step: { method: 'deleteBlock', blockId: 'b' } },
  ])
})

test('带着子列表的项退格并进上面的段落：段落装不下子列表，子列表排在段落后面', () => {
  const sub = list('sub', [item('x', '子')])
  const h = new EditorHarness([p('p1', '上文'), list('L', [item('a', '甲', [sub])])])
  executeMerge(h.ctx, 'a')
  assert.deepEqual(h.tree, [p('p1', '上文甲'), list('sub', [item('x', '子')])])
  assert.deepEqual(h.commits, [
    { label: 'insert:sub', step: { method: 'insertBlock', at: { parent: undefined, after: 'p1' }, block: sub } },
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '上文甲' } } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
})

test('段末 Delete 并进下一块：正文接在后面；下一块不是文本块或带着子块就不并', () => {
  const h = new EditorHarness([p('p1', '前'), p('p2', '后')])
  executeMergeNext(h.ctx, 'p1')
  assert.deepEqual(h.tree, [p('p1', '前后')])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:p1', 'delete:p2'])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 1, soon: false }])
  // 下一块是只有一项的列表：列表容器跳过，并的是那一项，列表跟着删
  const single = new EditorHarness([p('p1', '前'), list('L', [item('a', '甲')])])
  executeMergeNext(single.ctx, 'p1')
  assert.deepEqual(single.tree, [p('p1', '前甲')])
  assert.deepEqual(single.commits.map((commit) => commit.label), ['update:p1', 'delete:L'])
  const blocked = new EditorHarness([p('p1', '前'), code('c1', 'x'), p('p2', '文'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])])
  executeMergeNext(blocked.ctx, 'p1')
  executeMergeNext(blocked.ctx, 'p2')
  assert.deepEqual(blocked.tree, [p('p1', '前'), code('c1', 'x'), p('p2', '文'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])])
  assert.deepEqual(blocked.commits, [])
})

// ─── 删除 ───

test('删掉一个块：光标到前一块末尾；删文档第一块时光标到后一块开头', () => {
  const h = new EditorHarness([p('p1', '一'), p('p2', '二'), p('p3')])
  executeDelete(h.ctx, 'p2')
  assert.deepEqual(h.tree, [p('p1', '一'), p('p3')])
  assert.deepEqual(h.commits, [{ label: 'delete:p2', step: { method: 'deleteBlock', blockId: 'p2' } }])
  assert.deepEqual(h.cancelled, ['p2'])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 1, soon: true }])
  const first = new EditorHarness([p('p1', '一'), p('p2', '二')])
  executeDelete(first.ctx, 'p1')
  assert.deepEqual(first.focus, [{ blockId: 'p2', offset: 0, soon: true }])
})

test('文档只剩一个块时不删；块不存在也不删', () => {
  const h = new EditorHarness([p('p1')])
  executeDelete(h.ctx, 'p1')
  executeDelete(h.ctx, 'nope')
  assert.deepEqual(h.tree, [p('p1')])
  assert.deepEqual(h.commits, [])
})

test('删掉列表里唯一的一项：空掉的列表跟着删，光标到列表上面那一块末尾', () => {
  const h = new EditorHarness([p('p1', '上文'), list('L', [item('a', '甲')]), p('p3')])
  executeDelete(h.ctx, 'a')
  assert.deepEqual(h.tree, [p('p1', '上文'), p('p3')])
  assert.deepEqual(h.commits, [{ label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } }])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 2, soon: true }])
})

test('删掉空的列表项：往前删光标到前一项末尾，往后删到后一项开头', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b'), item('c', '丙')])])
  executeDeleteListItem(h.ctx, 'b', 'backward')
  assert.deepEqual(h.tree, [list('L', [item('a', '甲'), item('c', '丙')])])
  assert.deepEqual(h.commits, [{ label: 'delete:b', step: { method: 'deleteBlock', blockId: 'b' } }])
  assert.deepEqual(h.focus, [{ blockId: 'a', offset: 1, soon: true }])
  h.focus.length = 0
  executeDeleteListItem(h.ctx, 'c', 'forward')
  assert.deepEqual(h.tree, [list('L', [item('a', '甲')])])
  // c 是列表里最后一项、前面没有别的块了：往后删光标退到前一项末尾
  assert.deepEqual(h.focus, [{ blockId: 'a', offset: 1, soon: true }])
})

test('往前删顶层列表里唯一的空项：换成空段落，走的是结束列表', () => {
  const h = new EditorHarness([p('p1', '上文'), list('L', [item('a')])])
  executeDeleteListItem(h.ctx, 'a', 'backward')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p1', '上文'), p(fresh)])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh) } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
})

test('往前删带着子列表的顶层空项：换成空段落，子列表挪到段落后面，不跟着这一项一起没', () => {
  const h = new EditorHarness([list('L', [item('a', '', [list('sub', [item('x', '子')])]), item('b', '乙')])])
  executeDeleteListItem(h.ctx, 'a', 'backward')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('L', [item('b', '乙')]), p(fresh), list('sub', [item('x', '子')])])
  assert.deepEqual(h.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh) } },
    { label: 'move:sub', step: { method: 'moveBlock', blockId: 'sub', to: { parent: undefined, after: fresh } } },
    { label: 'delete:a', step: { method: 'deleteBlock', blockId: 'a' } },
  ])
})

test('往后删带着子列表的空项：子列表先挪到列表后面，再删这一项；光标到后一项开头', () => {
  const h = new EditorHarness([list('L', [item('a', '', [list('sub', [item('x', '子')])]), item('b', '乙')])])
  executeDeleteListItem(h.ctx, 'a', 'forward')
  assert.deepEqual(h.tree, [list('L', [item('b', '乙')]), list('sub', [item('x', '子')])])
  assert.deepEqual(h.commits, [
    { label: 'move:sub', step: { method: 'moveBlock', blockId: 'sub', to: { parent: undefined, after: 'L' } } },
    { label: 'delete:a', step: { method: 'deleteBlock', blockId: 'a' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'b', offset: 0, soon: true }])
})

test('跨块选区删除：父块和子块都选中时只删父块，光标到选区前一块末尾', () => {
  const h = new EditorHarness([p('p0', '零'), p('p1', '一'), list('L', [item('a'), item('b')])])
  executeDeleteRange(h.ctx, ['p1', 'L', 'a'])
  assert.deepEqual(h.tree, [p('p0', '零')])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['delete:p1', 'delete:L'])
  assert.deepEqual(h.cancelled, ['p1', 'L', 'a'])
  assert.deepEqual(h.focus, [{ blockId: 'p0', offset: 1, soon: true }])
})

test('跨块选区删光了列表里的项：空掉的列表跟着删；选区前一块是列表就没了，空表不补光标', () => {
  const h = new EditorHarness([p('p1', '一'), list('L', [item('a'), item('b')])])
  executeDeleteRange(h.ctx, ['a', 'b'])
  assert.deepEqual(h.tree, [p('p1', '一')])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['delete:a', 'delete:b', 'delete:L'])
  assert.deepEqual(h.focus, [], '选区前一块是那个列表，列表没了就没地方放光标')
})

test('跨块选区删光了全部块：补一个空段落，先插段落再删块', () => {
  const all = new EditorHarness([p('p1'), list('L', [item('a')])])
  executeDeleteRange(all.ctx, ['p1', 'L', 'a'])
  const fresh = focused(all)
  assert.deepEqual(all.tree, [p(fresh)])
  assert.deepEqual(all.commits, [
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: {}, block: p(fresh) } },
    { label: 'delete:p1', step: { method: 'deleteBlock', blockId: 'p1' } },
    { label: 'delete:L', step: { method: 'deleteBlock', blockId: 'L' } },
  ])
  assert.deepEqual(all.cancelled, ['p1', 'L', 'a'])
  assert.deepEqual(all.focus, [{ blockId: fresh, offset: 0, soon: true }])
})

test('跨块选区删掉列表里最后一项：列表空了跟着删，补空段落而不是留空文档', () => {
  const h = new EditorHarness([list('L', [item('a', '甲')])])
  executeDeleteRange(h.ctx, ['a'])
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p(fresh)])
  assert.deepEqual(h.commits.map((commit) => commit.label), [`insert:${fresh}`, 'delete:a', 'delete:L'])
})

// ─── 换类型、改属性 ───

test('Markdown 快捷键换类型：类型、正文、属性一起换，旧类型的属性删掉', () => {
  const h = new EditorHarness([p('p1', '## 标题'), p('p2')])
  executeConvertBlock(h.ctx, { blockId: 'p1', content: '标题', blockType: 'heading', props: { level: 2 } })
  assert.deepEqual(h.tree, [heading('p1', '标题', 2), p('p2')])
  assert.deepEqual(h.commits, [
    {
      label: 'update:p1',
      step: {
        method: 'updateBlock',
        blockId: 'p1',
        change: { block_type: 'heading', content: '标题', set_props: { level: 2 }, remove_props: [] },
      },
    },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'p1', offset: 2, soon: true }])
  h.commits.length = 0
  executeConvertBlock(h.ctx, { blockId: 'p1', content: '标题', blockType: 'paragraph' })
  assert.deepEqual(h.tree, [p('p1', '标题'), p('p2')])
  assert.deepEqual(h.commits[0]?.step.change, { block_type: 'paragraph', content: '标题', set_props: {}, remove_props: ['level'] })
})

test('段落转列表：块本身变成列表，正文进它唯一的列表项；勾选属性落在项上', () => {
  const h = new EditorHarness([p('p1', '要做'), p('p2')])
  executeConvertBlock(h.ctx, { blockId: 'p1', content: '要做', blockType: 'list', props: { ordered: true, checked: true } })
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('p1', [item(fresh, '要做', [], { checked: true })], true), p('p2')])
  assert.deepEqual(h.commits, [
    {
      label: 'update:p1',
      step: {
        method: 'updateBlock',
        blockId: 'p1',
        change: { block_type: 'list', content: null, set_props: { ordered: true }, remove_props: [] },
      },
    },
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: 'p1' }, block: item(fresh, '要做', [], { checked: true }) } },
  ])
  assert.deepEqual(h.focus, [{ blockId: fresh, offset: 2, soon: true }])
})

test('转成分割线：分割线不能输入，后面紧跟一个空段落接着写', () => {
  const h = new EditorHarness([p('p1', '---'), p('p2')])
  executeConvertBlock(h.ctx, { blockId: 'p1', content: '', blockType: 'thematic_break' })
  const fresh = focused(h)
  assert.deepEqual(h.tree, [rule('p1'), p(fresh), p('p2')])
  assert.deepEqual(h.commits, [
    {
      label: 'update:p1',
      step: { method: 'updateBlock', blockId: 'p1', change: { block_type: 'thematic_break', content: null, set_props: {}, remove_props: [] } },
    },
    { label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'p1' }, block: p(fresh) } },
  ])
})

test('列表转列表：项原样留着，只换列表属性，不再新建一项顶掉原来的', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')], false)])
  executeConvertBlock(h.ctx, { blockId: 'L', content: '', blockType: 'list', props: { ordered: true } })
  assert.deepEqual(h.tree, [list('L', [item('a', '甲'), item('b', '乙')], true)])
  assert.deepEqual(h.commits, [
    {
      label: 'update:L',
      step: {
        method: 'updateBlock',
        blockId: 'L',
        change: { block_type: 'list', content: null, set_props: { ordered: true }, remove_props: [] },
      },
    },
  ])
  assert.deepEqual(h.focus, [])
})

test('图片块转成段落：旧引用和旧属性都清掉，树和发出去的改动都不带媒体键', () => {
  const image: BlockNodeView = {
    id: 'img1',
    type: 'image',
    ref: 'asset-1',
    props: { caption: '说明', width: '50%' },
    children: [],
  }
  const h = new EditorHarness([image, p('p2')])
  executeConvertBlock(h.ctx, { blockId: 'img1', content: '改写的正文', blockType: 'paragraph' })
  assert.deepEqual(h.tree, [p('img1', '改写的正文'), p('p2')])
  assert.equal('ref' in h.tree[0]!, false)
  assert.deepEqual(h.commits, [
    {
      label: 'update:img1',
      step: {
        method: 'updateBlock',
        blockId: 'img1',
        change: {
          block_type: 'paragraph',
          content: '改写的正文',
          set_props: {},
          remove_props: ['caption', 'width'],
          reference: null,
        },
      },
    },
  ])
})

test('新类型装不下现有的子块：不转，什么都不发', () => {
  const tree = [list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])]
  const h = new EditorHarness(tree)
  executeConvertBlock(h.ctx, { blockId: 'a', content: '甲', blockType: 'paragraph' })
  assert.equal(h.tree, tree)
  assert.deepEqual(h.commits, [])
})

test('改正文、引用、属性：给 null 是清掉，不给是不动，属性同名覆盖、点名的删掉', () => {
  const h = new EditorHarness([{ ...heading('h1', '标题'), props: { level: 1, foo: 'x' } }, p('p2')])
  executeUpdateBlock(h.ctx, { blockId: 'h1', content: null, ref: 'ref-1', props: { level: 2 }, removeProps: ['foo'] })
  assert.deepEqual(h.tree, [{ id: 'h1', type: 'heading', props: { level: 2 }, children: [], ref: 'ref-1' }, p('p2')])
  assert.deepEqual(h.commits, [
    {
      label: 'update:h1',
      step: {
        method: 'updateBlock',
        blockId: 'h1',
        change: { content: null, reference: 'ref-1', set_props: { level: 2 }, remove_props: ['foo'] },
      },
    },
  ])
  h.commits.length = 0
  executeUpdateBlock(h.ctx, { blockId: 'h1', props: { foo: 'y' } })
  assert.deepEqual(h.commits[0]?.step.change, { set_props: { foo: 'y' } })
  assert.equal('content' in h.commits[0]!.step.change, false)
})

test('改属性前先把这一块待发的正文发出去；块不存在什么都不发', () => {
  const h = new EditorHarness([p('p1', '正文')], null, ['p1'])
  executeUpdateBlock(h.ctx, { blockId: 'p1', props: { foo: 'y' } })
  assert.deepEqual(h.commits, [
    { label: 'content:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '正文' } } },
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { set_props: { foo: 'y' } } } },
  ])
  const missing = new EditorHarness([p('p1')])
  executeUpdateBlock(missing.ctx, { blockId: 'nope', content: 'x' })
  assert.deepEqual(missing.commits, [])
})

test('切换列表的有序无序：改 ordered 属性；不是列表就不动', () => {
  const h = new EditorHarness([list('L', [item('a', '甲')])])
  executeToggleListType(h.ctx, 'L')
  assert.deepEqual(h.tree, [list('L', [item('a', '甲')], true)])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:L'])
  executeToggleListType(h.ctx, 'a')
  assert.deepEqual(h.commits.length, 1)
})

// ─── 移动 ───

test('拖到一块的后面：连子树挪过去；拖进自己的子块或装不下的地方就不动', () => {
  const h = new EditorHarness([p('p1', '一'), p('p2', '二'), p('p3', '三')])
  executeMove(h.ctx, { blockId: 'p3', target: { blockId: 'p1', position: 'after' } })
  assert.deepEqual(h.tree, [p('p1', '一'), p('p3', '三'), p('p2', '二')])
  assert.deepEqual(h.commits, [{ label: 'move:p3', step: { method: 'moveBlock', blockId: 'p3', to: { parent: undefined, after: 'p1' } } }])
  assert.deepEqual(h.focus, [{ blockId: 'p3', offset: 0, soon: true }])
  const nested = new EditorHarness([list('L', [item('a', '甲')]), p('p1')])
  executeMove(nested.ctx, { blockId: 'L', target: { blockId: 'a', position: 'after' } })
  executeMove(nested.ctx, { blockId: 'p1', target: { blockId: 'a', position: 'after' } })
  assert.deepEqual(nested.tree, [list('L', [item('a', '甲')]), p('p1')])
  assert.deepEqual(nested.commits, [])
})

test('列表项拖出列表：根下不许有孤儿项，拖到列表外面的块前后都不动、什么都不发；整个列表拖到根下别处可以', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')]), p('p1')])
  assert.equal(executeMove(h.ctx, { blockId: 'a', target: { blockId: 'p1', position: 'before' } }), false)
  assert.equal(executeMove(h.ctx, { blockId: 'a', target: { blockId: 'p1', position: 'after' } }), false)
  assert.deepEqual(h.tree, [list('L', [item('a', '甲'), item('b', '乙')]), p('p1')])
  assert.deepEqual(h.commits, [])
  // 列表里的项和别的列表的项换位可以：还是在列表里
  const other = list('M', [item('c', '丙')])
  const two = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')]), other])
  assert.equal(executeMove(two.ctx, { blockId: 'a', target: { blockId: 'c', position: 'before' } }), true)
  assert.deepEqual(two.tree, [list('L', [item('b', '乙')]), list('M', [item('a', '甲'), item('c', '丙')])])
  assert.deepEqual(two.commits, [{ label: 'move:a', step: { method: 'moveBlock', blockId: 'a', to: { parent: 'M', before: 'c' } } }])
  const whole = new EditorHarness([p('p0'), list('L', [item('a', '甲')]), p('p1')])
  assert.equal(executeMove(whole.ctx, { blockId: 'L', target: { blockId: 'p1', position: 'after' } }), true)
  assert.deepEqual(whole.tree, [p('p0'), p('p1'), list('L', [item('a', '甲')])])
})

test('Tab：前一项没有子列表就新建一个，选中的项挪进去；光标留在原偏移', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')])], { blockId: 'b', offset: 1 })
  executeIndentListItem(h.ctx, ['b'])
  const sub = h.tree[0].children[0].children[0]
  assert.deepEqual(h.tree, [list('L', [item('a', '甲', [list(sub.id, [item('b', '乙')])])])])
  assert.deepEqual(h.commits, [
    { label: `insert:${sub.id}`, step: { method: 'insertBlock', at: { parent: 'a' }, block: list(sub.id, []) } },
    { label: 'move:b', step: { method: 'moveBlock', blockId: 'b', to: { parent: sub.id } } },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'b', offset: 1, soon: true }])
})

test('Tab：前一项末尾已有子列表就并进去；第一项不缩，什么都不发', () => {
  const h = new EditorHarness([list('L', [item('a', '甲', [list('sub', [item('x', '子')])]), item('b', '乙')])], { blockId: 'b', offset: 1 })
  executeIndentListItem(h.ctx, ['b'])
  assert.deepEqual(h.tree, [list('L', [item('a', '甲', [list('sub', [item('x', '子'), item('b', '乙')])])])])
  assert.deepEqual(h.commits, [{ label: 'move:b', step: { method: 'moveBlock', blockId: 'b', to: { parent: 'sub' } } }])
  const first = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙')])], { blockId: 'a', offset: 1 })
  executeIndentListItem(first.ctx, ['a'])
  assert.deepEqual(first.commits, [])
})

test('Shift+Tab：嵌套的项提到外层项后面，多项按原顺序一个接一个', () => {
  const h = new EditorHarness([list('L', [item('a', '甲', [list('sub', [item('x', '子'), item('y', '孙')])]), item('b', '乙')])], {
    blockId: 'y',
    offset: 1,
  })
  executeOutdentListItem(h.ctx, ['x', 'y'])
  // 子列表的项全提走了，空壳跟着删
  assert.deepEqual(h.tree, [list('L', [item('a', '甲'), item('x', '子'), item('y', '孙'), item('b', '乙')])])
  assert.deepEqual(h.commits, [
    { label: 'move:x', step: { method: 'moveBlock', blockId: 'x', to: { parent: 'L', after: 'a' } } },
    { label: 'move:y', step: { method: 'moveBlock', blockId: 'y', to: { parent: 'L', after: 'x' } } },
    { label: 'delete:sub', step: { method: 'deleteBlock', blockId: 'sub' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'x', offset: 1, soon: true }])
})

test('Shift+Tab 顶层列表的项：各项退出列表变成段落，落在列表后面，原文的先后不变', () => {
  const h = new EditorHarness([p('p0', '上文'), list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙')]), p('p3')])
  executeOutdentListItem(h.ctx, ['b', 'c'])
  const [yi, bing] = h.tree.slice(2, 4)
  assert.deepEqual(h.tree, [p('p0', '上文'), list('L', [item('a', '甲')]), p(yi!.id, '乙'), p(bing!.id, '丙'), p('p3')])
  // 后退出的先落位：段落都排在列表后面，先放丙再放乙，乙才排在丙前面
  assert.deepEqual(h.commits.map((commit) => commit.label), [`insert:${bing!.id}`, 'delete:c', `insert:${yi!.id}`, 'delete:b'])
  // 列表前面没有别的块：一样落在列表后面
  const last = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙'), item('c', '丙')])])
  executeOutdentListItem(last.ctx, ['b', 'c'])
  assert.deepEqual(last.tree, [list('L', [item('a', '甲')]), p(last.tree[1]!.id, '乙'), p(last.tree[2]!.id, '丙')])
})

test('Ctrl+Shift+↑：和上一块换位；↓和下一块换位', () => {
  const h = new EditorHarness([p('p1', '一'), p('p2', '二'), p('p3', '三')], { blockId: 'p2', offset: 1 })
  executeMoveVertical(h.ctx, 'p2', 'up')
  assert.deepEqual(h.tree, [p('p2', '二'), p('p1', '一'), p('p3', '三')])
  assert.deepEqual(h.commits, [{ label: 'move:p2', step: { method: 'moveBlock', blockId: 'p2', to: { parent: undefined, before: 'p1' } } }])
  assert.deepEqual(h.focus, [{ blockId: 'p2', offset: 1, soon: true }])
  h.commits.length = 0
  executeMoveVertical(h.ctx, 'p2', 'down')
  assert.deepEqual(h.tree, [p('p1', '一'), p('p2', '二'), p('p3', '三')])
  assert.deepEqual(h.commits, [{ label: 'move:p2', step: { method: 'moveBlock', blockId: 'p2', to: { parent: undefined, after: 'p1' } } }])
})

test('嵌套子列表的首项往上：挪进外层前一项下面新建的子列表，原来的子列表空了跟着删', () => {
  const h = new EditorHarness([list('L', [item('a', '甲'), item('b', '乙', [list('sub', [item('x', '子')])])])], { blockId: 'x', offset: 1 })
  executeMoveVertical(h.ctx, 'x', 'up')
  const created = h.tree[0].children[0].children[0]
  assert.deepEqual(h.tree, [list('L', [item('a', '甲', [list(created.id, [item('x', '子')])]), item('b', '乙')])])
  assert.deepEqual(h.commits, [
    { label: `insert:${created.id}`, step: { method: 'insertBlock', at: { parent: 'a' }, block: list(created.id, []) } },
    { label: 'move:x', step: { method: 'moveBlock', blockId: 'x', to: { parent: created.id } } },
    { label: 'delete:sub', step: { method: 'deleteBlock', blockId: 'sub' } },
  ])
  assert.deepEqual(h.focus, [{ blockId: 'x', offset: 1, soon: true }])
})

// ─── 新建、复制、导航 ───

test('块左边的加号：在它后面加一个空段落，和它做兄弟', () => {
  const h = new EditorHarness([p('p1', '一'), p('p2')])
  executeAddBlockAfter(h.ctx, 'p1')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [p('p1', '一'), p(fresh), p('p2')])
  assert.deepEqual(h.commits, [{ label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'p1' }, block: p(fresh) } }])
  executeAddBlockAfter(h.ctx, 'nope')
  assert.deepEqual(h.commits.length, 1)
})

test('加号加在列表项上：列表装不下段落，段落加在那个列表的后面', () => {
  const h = new EditorHarness([list('L', [item('a', '甲')]), p('p2')])
  executeAddBlockAfter(h.ctx, 'a')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [list('L', [item('a', '甲')]), p(fresh), p('p2')])
  assert.deepEqual(h.commits, [{ label: `insert:${fresh}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(fresh) } }])
})

test('代码块里 Ctrl+Enter：正文变了才发更新，再在代码块后面起一个段落', () => {
  const h = new EditorHarness([code('c1', 'x'), p('p2')])
  executeExitCodeBlock(h.ctx, 'c1', 'xy')
  const fresh = focused(h)
  assert.deepEqual(h.tree, [code('c1', 'xy'), p(fresh), p('p2')])
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:c1', `insert:${fresh}`])
  h.commits.length = 0
  executeExitCodeBlock(h.ctx, 'c1', 'xy')
  assert.deepEqual(h.commits.map((commit) => commit.label), [`insert:${focused(h)}`])
  executeExitCodeBlock(h.ctx, 'p2', 'not code')
  assert.deepEqual(h.commits.length, 1)
})

test('复制一个块连同子块：每块都是新 ID，新的排在它后面', () => {
  const source = list('L', [item('a', '甲', [list('sub', [item('x', '子')])])])
  const h = new EditorHarness([source, p('p2')])
  executeDuplicate(h.ctx, 'L')
  const copy = h.tree[1]
  assert.deepEqual(h.tree.map((block) => block.id), ['L', copy.id, 'p2'])
  assert.deepEqual(withoutIds(copy), withoutIds(source))
  assert.deepEqual(
    idsOf(copy),
    idsOf(copy).map((id) => (idsOf(source).includes(id) ? `撞了原树的 ${id}` : id)),
  )
  assert.deepEqual(h.commits, [{ label: `insert:${copy.id}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: copy } }])
})

test('上下光标：上一块是深度优先里前一个能放光标的块，列表容器的最后一项也算', () => {
  const h = new EditorHarness([p('p1', '一'), list('L', [item('a', '甲', [list('sub', [item('x', '子')])]), item('b', '乙')]), p('p2')])
  executeFocusPrevious(h.ctx, 'p2')
  executeFocusPrevious(h.ctx, 'a')
  executeFocusNext(h.ctx, 'p1')
  executeFocusPrevious(h.ctx, 'p1')
  assert.deepEqual(h.focus, [
    { blockId: 'b', offset: 1, soon: false },
    { blockId: 'p1', offset: 1, soon: false },
    { blockId: 'a', offset: 0, soon: false },
  ])
  assert.deepEqual(h.commits, [])
})

// ─── 智能粘贴 ───

test('粘贴多段：第一段并进当前块，其余连同光标后的文字一次 insert_many 排在后面', () => {
  const h = new EditorHarness([p('p1', '前后'), p('p2')], { blockId: 'p1', offset: 1 }, ['p1'])
  executeSmartPaste(h.ctx, { blockId: 'p1', blocks: [p('k0', '一'), p('k1', '二')] })
  const [, second, tail] = h.tree
  assert.deepEqual(h.tree, [p('p1', '前一'), p(second!.id, '二'), p(tail!.id, '后'), p('p2')])
  assert.deepEqual(h.commits, [
    { label: 'update:p1', step: { method: 'updateBlock', blockId: 'p1', change: { content: '前一' } } },
    {
      label: 'insert-many:2',
      step: {
        method: 'insertManyBlocks',
        at: { parent: undefined, after: 'p1' },
        blocks: [p(second!.id, '二'), p(tail!.id, '后')],
      },
    },
  ])
  assert.deepEqual(h.synced, [{ blockId: 'p1', content: '前一' }])
  assert.deepEqual(h.taken, ['p1'])
  assert.deepEqual(h.focus, [{ blockId: tail!.id, offset: 0, soon: true }])
})

test('粘贴三块：一次 insert_many 整批落盘，撤销一次整批回到粘贴前', () => {
  const h = new EditorHarness([p('p1', '前后'), p('p2')], { blockId: 'p1', offset: 1 })
  const undoStack = new UndoStack()
  runEditorCommand(
    h.ctx,
    { getTree: () => h.tree, getCursor: () => h.cursor, flushPendingSaves: () => {}, undoStack },
    (context) =>
      executeSmartPaste(context, {
        blockId: 'p1',
        blocks: [p('k0', '一'), p('k1', '二'), p('k2', '三')],
      }),
  )
  assert.deepEqual(
    h.tree.map((block) => block.content),
    ['前一', '二', '三', '后', ''],
  )
  assert.deepEqual(h.commits.map((commit) => commit.label), ['update:p1', 'insert-many:3'])
  const batch = h.commits[1]!.step
  assert.equal(batch.method, 'insertManyBlocks')
  if (batch.method === 'insertManyBlocks') {
    assert.deepEqual(batch.at, { parent: undefined, after: 'p1' })
    assert.deepEqual(batch.blocks.map((block) => block.content), ['二', '三', '后'])
  }
  const undone = undoStack.popUndo()
  assert.equal(undone?.type, 'structural')
  if (undone?.type === 'structural') {
    assert.deepEqual(undone.tree, [p('p1', '前后'), p('p2')], '整批粘贴是一条结构撤销')
  }
})

test('光标在列表项里粘贴多段：第一段并进这一项，列表装不下段落，其余的排在列表后面', () => {
  const h = new EditorHarness([p('p0', '上文'), list('L', [item('a', '甲')])], { blockId: 'a', offset: 1 })
  executeSmartPaste(h.ctx, { blockId: 'a', blocks: [p('k0', '一'), p('k1', '二')] })
  const second = h.tree[2]
  assert.deepEqual(h.tree, [p('p0', '上文'), list('L', [item('a', '甲一')]), p(second!.id, '二')])
  assert.deepEqual(h.commits, [
    { label: 'update:a', step: { method: 'updateBlock', blockId: 'a', change: { content: '甲一' } } },
    { label: `insert:${second!.id}`, step: { method: 'insertBlock', at: { parent: undefined, after: 'L' }, block: p(second!.id, '二') } },
  ])
  assert.deepEqual(h.focus, [{ blockId: second!.id, offset: 0, soon: true }])
})

test('粘贴的第一块不是段落：当前块只留光标前的文字，所有块排在后面，光标后的文字垫底', () => {
  const h = new EditorHarness([p('p1', '前后')], { blockId: 'p1', offset: 1 })
  executeSmartPaste(h.ctx, { blockId: 'p1', blocks: [heading('k0', '标题', 2), p('k1', '正文')] })
  assert.deepEqual(
    h.tree.map((block) => [block.type, block.content, block.props]),
    [
      ['paragraph', '前', {}],
      ['heading', '标题', { level: 2 }],
      ['paragraph', '正文', {}],
      ['paragraph', '后', {}],
    ],
  )
  assert.deepEqual(h.focus, [{ blockId: h.tree[3]!.id, offset: 0, soon: true }])
})