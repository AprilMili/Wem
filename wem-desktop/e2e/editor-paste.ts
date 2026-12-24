/**
 * 粘贴：node e2e/editor-paste.ts
 *
 * 往聚焦的块上派发 paste 事件（ClipboardEvent，clipboardData 里是 text/plain），走编辑器自己的 onPaste：
 * 单行写进当前块；多行先让内核 blocks.from_markdown 切成块，第一段是普通段落就并进当前块，其余各成一块
 * 排在后面，光标后面没写完的文字挪到最后。
 *
 * 不用系统剪贴板：headless Edge 的剪贴板就是用户桌面的那一份，测试不该动它。编辑器只认事件上的
 * clipboardData、不看 isTrusted，所以这样派发到处理函数时和真按 Ctrl+V 是同一个事件。
 *
 * 六个用例，每个都核对界面和落盘（粘贴出来的块 id 是随机的，比形状不比 id）：
 *   A. 单行 → 并进当前块，不开新块；
 *   B. 多行 Markdown（段落、标题、列表、代码块）贴在块末尾 → 第一段并进当前块，其余各成一块；
 *   C. 多行贴在块中间 → 光标后面的文字挪到最后，成一块；
 *   D. 两行软换行（内核切成一段）→ 整段写进当前块，不开新块，换行留着（正文里就是一个换行符）；
 *   E. 列表项末尾贴多行 → 第一段并进这一项，其余的段落排在列表后面（列表装不下段落）；
 *   F. 列表项中间贴多行 → 剩下的半句挪到列表后面。
 * 最后 Ctrl+Z 撤销 F、Ctrl+Y 重做，树都要对。
 */
import assert from 'node:assert/strict'
import type { Page } from 'puppeteer-core'
import { withWem, type Wem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  countBlocks,
  createDocument,
  openDocInUi,
  readDomTree,
  redo,
  setCaret,
  signature,
  undo,
  waitForDom,
  waitForSavedTree,
  type Block,
  type DomBlock,
  WAIT_MS,
} from './editor.ts'

const TITLE = '粘贴场景'
/** 粘贴出来的块 id 是随机的，期望里写不进去：只比形状 */
const SHAPE = { withIds: false }

const MULTI = ['第一段', '', '## 小标题', '', '- 项一', '- 项二', '', '```js', 'console.log(1)', '```'].join('\n')

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  const { workspace, docId } = await createDocument(w, TITLE)
  const listBlock: Block = {
    id: 'l1',
    type: 'list',
    props: { ordered: false },
    children: [
      { id: 'i1', type: 'list_item', content: '原项一' },
      { id: 'i2', type: 'list_item', content: '原项二' },
    ],
  }
  await appendBlocks(w, workspace, docId, [{ id: 'p1', type: 'paragraph', content: '前缀后缀' }, listBlock])
  await adoptPersonalSpace(w)
  await openDocInUi(page, TITLE, countBlocks([{ id: 'p1', type: 'paragraph' }, listBlock]))

  // ─── A. 单行 ───
  await setCaret(page, 'p1', 2)
  await expectBoth(w, workspace, docId, 'A 单行', [p('前缀插入一行后缀'), listBlock], '插入一行')

  // ─── B. 多行贴在块末尾 ───
  await setCaret(page, 'p1', 9)
  const afterB = [p('前缀插入一行后缀第一段'), h('小标题', 2), list('项一', '项二'), code('console.log(1)', 'js'), listBlock]
  const savedB = await expectBoth(w, workspace, docId, 'B 末尾贴多行', afterB, MULTI)
  const pasted = savedB.document.children
  assert.equal(pasted[1]?.props?.level, 2, '贴出来的标题该是二级')
  assert.equal(pasted[3]?.props?.language, 'js', '贴出来的代码块该带着语言')
  console.log(`        贴出来的标题级别 ${String(pasted[1]?.props?.level)}，代码块语言 ${String(pasted[3]?.props?.language)}`)
  console.log(`截图    ${await w.shot('paste-multi')}`)

  // ─── C. 多行贴在块中间 ───
  await setCaret(page, 'p1', 3)
  const afterC = [p('前缀插A'), p('B'), p('入一行后缀第一段'), ...afterB.slice(1)]
  await expectBoth(w, workspace, docId, 'C 中间贴多行', afterC, 'A\n\nB')

  // ─── D. 两行软换行：内核切成一段，整段写进当前块 ───
  let tree = asBlocks(await readDomTree(page))
  const blockB = findBlock(tree, (block) => block.content === 'B')
  assert.ok(blockB !== undefined, 'C 之后该有一段「B」')
  await setCaret(page, blockB.id, 1)
  const softStart = Date.now()
  await paste(page, '行一\n行二')
  await page.waitForFunction(
    (id) =>
      (document.querySelector(`[data-block-id="${id}"] > .wem-block-content [contenteditable="true"]`)?.textContent ?? '').includes('行二'),
    { timeout: WAIT_MS },
    blockB.id,
  )
  tree = asBlocks(await readDomTree(page))
  const soft = findBlock(tree, (block) => block.id === blockB.id)
  assert.ok(soft !== undefined)
  assert.equal(tree.length, afterC.length, '内核切成一段时不开新块')
  const softText = soft.content ?? ''
  assert.equal(softText, 'B行一\n行二', '软换行要留住：两行之间是一个换行符')
  await waitForSavedTree(w, workspace, docId, signature(tree, SHAPE), 'D 软换行', SHAPE)
  const softHtml = await page.evaluate(
    (id) => document.querySelector(`[data-block-id="${id}"] > .wem-block-content [contenteditable="true"]`)?.innerHTML ?? '',
    blockB.id,
  )
  assert.equal(softHtml, 'B行一<br>行二', 'DOM 里两行之间该是一个 br')
  console.log(`D 软换行      两行贴进「B」：块数不变 ✓，换行留着，${Date.now() - softStart} ms 看得见并落盘`)
  console.log(`        这一段的正文 ${JSON.stringify(softText)}`)
  console.log(`        这一段的 DOM   ${JSON.stringify(softHtml)}`)

  // ─── E. 列表项末尾贴多行 ───
  await setCaret(page, 'i2', 3)
  const afterE = replaceBlock(tree, 'l1', (list) => ({
    ...list,
    children: [list.children![0]!, { ...list.children![1]!, content: '原项二甲' }],
  }))
  afterE.push(p('乙'))
  await expectBoth(w, workspace, docId, 'E 列表项末尾', afterE, '甲\n\n乙')
  tree = asBlocks(await readDomTree(page))
  const beforeF = signature(tree, SHAPE)

  // ─── F. 列表项中间贴多行 ───
  await setCaret(page, 'i1', 1)
  const afterF = replaceBlock(tree, 'l1', (list) => ({
    ...list,
    // 光标在「原」和「项一」之间：前半句「原」后面接 X，后半句「项一」挪到最后
    children: [{ ...list.children![0]!, content: '原X' }, list.children![1]!],
  }))
  // 列表后面：Y、剩下的半句「项一」、E 贴出来的「乙」
  afterF.splice(afterF.length - 1, 0, p('Y'), p('项一'))
  await expectBoth(w, workspace, docId, 'F 列表项中间', afterF, 'X\n\nY')
  const withF = signature(afterF, SHAPE)

  // ─── 撤销、重做 ───
  const undoStart = Date.now()
  await undo(page)
  await waitForDom(page, beforeF, '撤销 F', SHAPE)
  await waitForSavedTree(w, workspace, docId, beforeF, '撤销 F', SHAPE)
  console.log(`撤销    Ctrl+Z 退回 F 之前：界面和落盘都对，${Date.now() - undoStart} ms`)
  const redoStart = Date.now()
  await redo(page)
  await waitForDom(page, withF, '重做 F', SHAPE)
  await waitForSavedTree(w, workspace, docId, withF, '重做 F', SHAPE)
  console.log(`重做    Ctrl+Y 回到 F 之后：界面和落盘都对，${Date.now() - redoStart} ms`)
  console.log(`截图    ${await w.shot('paste-final')}`)
})

console.log(`\n粘贴场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

// ─── 步骤 ──────────────────────────────────────────────────────────

/** 贴一段，等界面和后端都变成期望的形状，打印两头的耗时；交回后端存的那一份 */
async function expectBoth(
  w: Wem,
  workspace: string,
  docId: string,
  label: string,
  expected: Block[],
  text: string,
): Promise<Awaited<ReturnType<typeof waitForSavedTree>>> {
  const page = w.page
  const lines = signature(expected, SHAPE)
  const started = Date.now()
  const handled = await paste(page, text)
  assert.ok(handled, `用例 ${label}：编辑器没有接这次粘贴（paste 事件没被 preventDefault）`)
  await waitForDom(page, lines, label, SHAPE)
  const domMs = Date.now() - started
  const snapshot = await waitForSavedTree(w, workspace, docId, lines, label, SHAPE)
  console.log(
    `${label.padEnd(10)} 贴 ${JSON.stringify(text.length > 24 ? `${text.slice(0, 24)}…` : text)} → ${expected.length} 个顶层块：界面 ${domMs} ms，落盘 ${Date.now() - started} ms`,
  )
  return snapshot
}

/** 交回 true 表示编辑器接了这次粘贴（它 preventDefault 了） */
async function paste(page: Page, text: string): Promise<boolean> {
  return page.evaluate(dispatchPaste, text)
}

// ─── 树的写法与改法 ────────────────────────────────────────────────

function p(text: string): Block {
  return { id: '', type: 'paragraph', content: text }
}

function h(text: string, level: number): Block {
  return { id: '', type: 'heading', content: text, props: { level } }
}

function list(...items: string[]): Block {
  return {
    id: '',
    type: 'list',
    props: { ordered: false },
    children: items.map((content) => ({ id: '', type: 'list_item', content })),
  }
}

function code(text: string, language: string): Block {
  return { id: '', type: 'code_block', content: text, props: { language } }
}

/** 界面读出来的树当成 Block 用：带着真实的 id，下面的步骤才能把光标放进粘贴出来的块 */
function asBlocks(dom: DomBlock[]): Block[] {
  return dom.map((block) => ({ id: block.id, type: block.type, content: block.text, children: asBlocks(block.children) }))
}

function findBlock(tree: Block[], matches: (block: Block) => boolean): Block | undefined {
  for (const block of tree) {
    if (matches(block)) return block
    const nested = findBlock(block.children ?? [], matches)
    if (nested !== undefined) return nested
  }
  return undefined
}

function replaceBlock(tree: Block[], id: string, make: (block: Block) => Block): Block[] {
  return tree.map((block) => {
    if (block.id === id) return make(block)
    return { ...block, children: replaceBlock(block.children ?? [], id, make) }
  })
}

// ─── 页面侧 ────────────────────────────────────────────────────────

/** 交回 true 表示编辑器接了这次粘贴（它 preventDefault 了） */
function dispatchPaste(text: string): boolean {
  const el = document.activeElement as HTMLElement | null
  if (el === null || !el.isContentEditable) {
    throw new Error(`焦点不在可编辑块里：${el?.className ?? '没有焦点'}`)
  }
  const data = new DataTransfer()
  data.setData('text/plain', text)
  return !el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
}
