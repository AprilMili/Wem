/**
 * 重块的按需挂载（code_block / table）：node e2e/editor-heavy.ts
 *
 * 文档约 160 块：开头一个代码块（进视口就挂），中间一段 90 个段落之后是中段标题、代码块和表格，
 * 再 60 个段落之后是远处的标题、代码块和带暗号的表格。验证六件事：
 *
 * 1. 打开时只有视口附近的代码块挂了（CodeMirror 实例 1 个），其余重块只是占位 div；表格一个都没挂。
 * 2. 拖拽在重块旁边照常：段落 p1 拖到代码块 cTop 前面，落盘核对。
 * 3. 大纲跳到中段标题：同一次滚动把没挂的中段代码块和表格带进视口上下各一屏以内，它们按需挂上；
 *    校准之后占位高度贴得住（和挂上后的真实高度相差 ≤ 2 px）。
 * 4. 刚挂上的代码块里打字、Ctrl+Z 撤销：界面和落盘都回到原文。
 * 5. 搜索跳到远处的表格（之前还只是占位）：点结果时先把它挂上、滚进视口，占位高度对得上，
 *    滚动高度不跳。（全文索引现在也收代码块里的文字。）
 * 6. 全部走完之后页面上的占位清零，代码块 3 个、表格 2 个都挂上了。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem, type Wem } from './harness.ts'
import { dragBlock } from './dragBlock.ts'
import {
  adoptPersonalSpace,
  appendBlocksMany,
  countBlocks,
  createDocument,
  getSnapshot,
  openDocInUi,
  readDomTree,
  setCaret,
  waitSaved,
  WAIT_MS,
  type Block,
  type DomBlock,
  type Snapshot,
} from './editor.ts'

const TITLE = '重块懒挂载'
// 搜索暗号要短：一格放得下一行的字才不折行（一行放不下的长格子会多占一行高，占位估计本来就不算折行）
const FAR_TABLE_TOKEN = 'FARTOK7c2d'
/** 估计和真实高度最多差这么多像素 */
const HEIGHT_TOLERANCE_PX = 2

const PARAGRAPH = '这一段夹在重块之间，用来把后面的代码块和表格推到视口上下各一屏以外。'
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
  '// 每一块都是一个 CodeMirror 实例：没滚到跟前不该建',
  'const total = blocks.length',
  'console.log(`blocks: ${total}`)',
]
const TABLE_MD = [
  '| 列一 | 列二 | 列三 | 列四 |',
  '| --- | --- | --- | --- |',
  '| 一 | 二 | 三 | 四 |',
  '| 五 | 六 | 七 | 八 |',
  '| 九 | 十 | 十一 | 十二 |',
].join('\n')

function buildDoc(): Block[] {
  const blocks: Block[] = [
    { id: 'h0', type: 'heading', content: '重块懒挂载', props: { level: 1 } },
    { id: 'p0', type: 'paragraph', content: '开头一段，下面紧跟一个代码块。' },
    { id: 'cTop', type: 'code_block', content: CODE_LINES.join('\n'), props: { language: 'typescript' } },
    { id: 'p1', type: 'paragraph', content: '紧跟代码块后面的一段。' },
  ]
  for (let index = 2; index <= 91; index++) {
    blocks.push({ id: `p${index}`, type: 'paragraph', content: `第 ${index} 段：${PARAGRAPH}` })
  }
  blocks.push({ id: 'hMid', type: 'heading', content: '中段的标题', props: { level: 2 } })
  blocks.push({ id: 'cMid', type: 'code_block', content: CODE_LINES.join('\n'), props: { language: 'typescript' } })
  blocks.push({ id: 'tMid', type: 'table', content: TABLE_MD })
  for (let index = 92; index <= 151; index++) {
    blocks.push({ id: `p${index}`, type: 'paragraph', content: `第 ${index} 段：${PARAGRAPH}` })
  }
  blocks.push({ id: 'hFar', type: 'heading', content: '远处的标题', props: { level: 2 } })
  blocks.push({ id: 'cFar', type: 'code_block', content: CODE_LINES.join('\n'), props: { language: 'typescript' } })
  blocks.push({ id: 'tFar', type: 'table', content: TABLE_MD.replace('| 九 |', `| ${FAR_TABLE_TOKEN} |`) })
  blocks.push({ id: 'pLast', type: 'paragraph', content: '收尾一段。' })
  return blocks
}

interface Placeholder {
  id: string
  kind: string
  height: number
}

interface HeavyState {
  placeholders: Placeholder[]
  cmEditors: number
  tables: number
  scrollHeight: number
  scrollTop: number
}

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  await page.setViewport({ width: 1440, height: 900 })
  const workspace = (await w.rpc<{ workspace: { id: string } }>('workspaces.init', { path: w.workspaceDir })).workspace.id
  await adoptPersonalSpace(w)
  const { docId } = await createDocument(w, TITLE)
  const blocks = buildDoc()
  await appendBlocksMany(w, workspace, docId, blocks)
  await openDocInUi(page, TITLE, countBlocks(blocks))
  await page.setDragInterception(true)

  // ─── 1. 打开时只挂视口附近的 ───
  await waitMounted(page, 'cTop')
  await sleep(300)
  const opened = await readHeavyState(page)
  const openedIds = opened.placeholders.map((item) => item.id)
  for (const id of ['cMid', 'tMid', 'cFar', 'tFar']) {
    assert.ok(openedIds.includes(id), `打开时 ${id} 该还是占位（现在占位：${openedIds.join(', ')}）`)
  }
  assert.equal(opened.cmEditors, 1, `打开时只该挂开头那一个代码块的 CodeMirror 实例（现在 ${opened.cmEditors} 个）`)
  assert.equal(opened.tables, 0, '打开时表格一个都不该挂')
  const estimate = new Map(opened.placeholders.map((item) => [item.id, item.height]))
  console.log(`打开    占位 ${opened.placeholders.length} 个（${openedIds.join(' ')}）；CodeMirror 实例 ${opened.cmEditors} 个，表格 ${opened.tables} 个 ✓`)
  console.log(`        占位高度：${opened.placeholders.map((item) => `${item.id} ${item.height.toFixed(0)}px`).join('，')}；滚动高度 ${opened.scrollHeight}`)

  // ─── 2. 拖拽在重块旁边照常 ───
  await dragBlock(w, 'p1', 'cTop', 'upper')
  const afterDrag = (await readDomTree(page)).slice(0, 4).map((block) => block.id)
  assert.deepEqual(afterDrag, ['h0', 'p0', 'p1', 'cTop'], 'p1 拖到 cTop 前面后顶层前四块应是 h0、p0、p1、cTop')
  const dragSavedMs = await waitPersistedShape(w, workspace, docId, page)
  assert.equal((await readHeavyState(page)).cmEditors, 1, '拖拽不动挂载状态：CodeMirror 实例还是 1 个')
  console.log(`拖拽    p1 → cTop 前面：顺序 ${afterDrag.join(' ')}，落盘核对 ${dragSavedMs} ms ✓`)

  // ─── 3. 大纲跳到中段标题：中段的代码块和表格被带进余量，按需挂上 ───
  // 停靠栏的开关认 pointerdown（拖去另一边也靠它），脚本里的 click() 不触发，得用真鼠标点
  await page.click('button.wem-dock-toggle[title="大纲"]')
  await page.waitForFunction(
    () => [...document.querySelectorAll<HTMLButtonElement>('button')].some((b) => b.title === '中段的标题'),
    { timeout: WAIT_MS },
  )
  await page.click('button[title="中段的标题"]')
  await waitMounted(page, 'cMid')
  await waitMounted(page, 'tMid')
  await waitFocused(page, 'hMid')
  assert.equal((await readHeavyState(page)).cmEditors, 2, '大纲跳到中段后：开头的和 cMid 两个代码块挂了')
  console.log('大纲    点「中段的标题」：光标停到 hMid，带进余量的 cMid、tMid 按需挂上 ✓')
  // 中段的代码块挂上时用的估计是开头那个真块校准过的，该贴得住
  const cMidActual = await actualHeight(page, 'cMid')
  const cMidEstimate = estimate.get('cMid')!
  assert.ok(
    Math.abs(cMidActual - cMidEstimate) <= HEIGHT_TOLERANCE_PX,
    `cMid 占位估计 ${cMidEstimate.toFixed(1)} px 和挂上后的真实高度 ${cMidActual.toFixed(1)} px 该差不超过 ${HEIGHT_TOLERANCE_PX} px`,
  )
  console.log(`占位    cMid：估计 ${cMidEstimate.toFixed(1)} px → 真实 ${cMidActual.toFixed(1)} px，差 ${Math.abs(cMidActual - cMidEstimate).toFixed(1)} px ✓`)
  const tMidInitial = estimate.get('tMid')!
  await sleep(300)
  const tMidActual = await actualHeight(page, 'tMid')
  console.log(`        tMid：初值估计 ${tMidInitial.toFixed(1)} px → 真实 ${tMidActual.toFixed(1)} px（第一个表格，挂上后才校准表格的估计）`)
  // 表格校准之后 tFar 的占位按新数重排
  const beforeFar: HeavyState = await readHeavyState(page)
  const tFarEstimate = beforeFar.placeholders.find((item) => item.id === 'tFar')?.height
  assert.ok(tFarEstimate !== undefined, `tMid 挂上后 tFar 该还是占位（现在占位：${beforeFar.placeholders.map((item) => item.id).join(', ')}）`)
  console.log(`        表格校准后 tFar 占位 ${tFarEstimate.toFixed(1)} px；此时滚动高度 ${beforeFar.scrollHeight}`)

  // ─── 4. 刚挂上的代码块里打字、撤销 ───
  const cMidOriginal = CODE_LINES.join('\n')
  await setCaret(page, 'cMid', 0)
  await waitFocused(page, 'cMid', '.cm-editor')
  await page.keyboard.type('X')
  await waitSaved(w, workspace, docId, (snapshot) => contentOf(snapshot, 'cMid') === `X${cMidOriginal}`, 'cMid 里打的 X')
  assert.equal(blockText(await readDomTree(page), 'cMid'), `X${cMidOriginal}`, '界面上 cMid 该多出开头的 X')
  await page.keyboard.down('Control')
  await page.keyboard.press('z')
  await page.keyboard.up('Control')
  await waitSaved(w, workspace, docId, (snapshot) => contentOf(snapshot, 'cMid') === cMidOriginal, '撤销 cMid 里打的 X')
  assert.equal(blockText(await readDomTree(page), 'cMid'), cMidOriginal, '撤销之后界面上 cMid 该回到原文')
  console.log('打字    刚挂上的 cMid 里键入 X → 界面和后端都是 X + 原文；Ctrl+Z → 回到原文 ✓')

  // ─── 5. 搜索跳到远处的表格（还只是占位）：点结果先把它挂上、再滚进视口 ───
  const beforeJump = await readHeavyState(page)
  for (const id of ['cFar', 'tFar']) {
    assert.ok(beforeJump.placeholders.some((item) => item.id === id), `点搜索结果之前 ${id} 该还是占位`)
  }
  await openSearch(page)
  await page.click('input[placeholder="搜索正文…"]')
  await page.keyboard.type(FAR_TABLE_TOKEN)
  await page.waitForFunction(
    (token) => [...document.querySelectorAll<HTMLButtonElement>('button')].some((b) => (b.title ?? '').includes(token)),
    { timeout: WAIT_MS },
    FAR_TABLE_TOKEN,
  )
  const jumpStarted = performance.now()
  await page.evaluate((token) => {
    const hit = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) => (b.title ?? '').includes(token))
    hit?.click()
  }, FAR_TABLE_TOKEN)
  await waitMounted(page, 'tFar')
  const jumpMs = performance.now() - jumpStarted
  assert.ok(await inViewport(page, 'tFar'), '搜索结果跳过去之后 tFar 该滚进视口')
  // cFar 就在 tFar 上面，一起进了视口余量，也跟着挂上
  await waitMounted(page, 'cFar')
  console.log(`搜索    点含表格暗号的结果 → tFar 从占位换成真表格并滚进视口（${jumpMs.toFixed(0)} ms），上面的 cFar 一起挂上 ✓`)
  await sleep(300)
  const tFarActual = await actualHeight(page, 'tFar')
  assert.ok(
    Math.abs(tFarActual - tFarEstimate) <= HEIGHT_TOLERANCE_PX,
    `tFar 占位估计 ${tFarEstimate.toFixed(1)} px 和真实高度 ${tFarActual.toFixed(1)} px 该差不超过 ${HEIGHT_TOLERANCE_PX} px`,
  )
  const cells = await page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('[data-block-id="tFar"] .wem-tableblock-cell-input')).map(
      (el) => el.value,
    ),
  )
  assert.ok(cells.includes(FAR_TABLE_TOKEN), `tFar 挂上后该看得见格里的暗号，现在是：${cells.join(' | ')}`)
  console.log(`占位    tFar：校准后估计 ${tFarEstimate.toFixed(1)} px → 真实 ${tFarActual.toFixed(1)} px，差 ${Math.abs(tFarActual - tFarEstimate).toFixed(1)} px ✓`)

  // ─── 6. 收尾：占位清零，真块都挂上了，滚动高度没跳 ───
  const final = await readHeavyState(page)
  assert.equal(final.placeholders.length, 0, `走完之后页面上不该还有占位：${final.placeholders.map((item) => item.id).join(', ')}`)
  assert.equal(final.cmEditors, 3, '三个代码块都挂上了')
  assert.equal(final.tables, 2, '两张表格都挂上了')
  assert.ok(
    Math.abs(final.scrollHeight - beforeFar.scrollHeight) <= HEIGHT_TOLERANCE_PX * 2,
    `cFar、tFar 挂上前后滚动高度该不跳（每块差 ≤ ${HEIGHT_TOLERANCE_PX} px）：${beforeFar.scrollHeight} → ${final.scrollHeight}`,
  )
  console.log(`收尾    占位 0 个，CodeMirror 实例 ${final.cmEditors} 个，表格 ${final.tables} 个；滚动高度 ${beforeFar.scrollHeight} → ${final.scrollHeight} ✓`)
  console.log(`        从打开（${opened.scrollHeight}）到全部挂完（${final.scrollHeight}），总差 ${Math.abs(final.scrollHeight - opened.scrollHeight).toFixed(0)} px`)
  console.log(`截图    ${await w.shot('heavy-final')}`)
})

console.log(`\n重块懒挂载场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

// ─── 页面侧 ────────────────────────────────────────────────────────

async function readHeavyState(page: Page): Promise<HeavyState> {
  return page.evaluate(() => {
    let scroller = document.querySelector<HTMLElement>('.wem-editor-root')
    while (scroller !== null) {
      const overflow = getComputedStyle(scroller).overflowY
      if ((overflow === 'auto' || overflow === 'scroll') && scroller.scrollHeight > scroller.clientHeight + 1) break
      scroller = scroller.parentElement
    }
    const el = scroller ?? (document.scrollingElement as HTMLElement)
    return {
      placeholders: Array.from(document.querySelectorAll<HTMLElement>('[data-heavy-placeholder]')).map((node) => ({
        id: node.getAttribute('data-heavy-block') ?? '',
        kind: node.getAttribute('data-heavy-placeholder') ?? '',
        height: node.getBoundingClientRect().height,
      })),
      cmEditors: document.querySelectorAll('.wem-editor-root .cm-editor').length,
      tables: document.querySelectorAll('.wem-editor-root .wem-tableblock').length,
      scrollHeight: el.scrollHeight,
      scrollTop: el.scrollTop,
    }
  })
}

async function waitMounted(page: Page, blockId: string): Promise<void> {
  await page.waitForFunction(
    (id) => {
      const root = document.querySelector(`[data-block-id="${id}"] > .wem-block-content`)
      return root !== null && root.querySelector('.wem-codeblock, .wem-tableblock') !== null && root.querySelector('[data-heavy-placeholder]') === null
    },
    { timeout: WAIT_MS },
    blockId,
  )
}

async function actualHeight(page: Page, blockId: string): Promise<number> {
  return page.evaluate((id) => {
    const el = document.querySelector(`[data-block-id="${id}"] > .wem-block-content .wem-codeblock, [data-block-id="${id}"] > .wem-block-content .wem-tableblock`)
    if (el === null) throw new Error(`块 ${id} 里没有挂上真块`)
    return el.getBoundingClientRect().height
  }, blockId)
}

/** 光标停在这块里（insideSelector 给了就还得落在那里面，比如 .cm-editor） */
async function waitFocused(page: Page, blockId: string, insideSelector?: string): Promise<void> {
  await page.waitForFunction(
    (id, inner) => {
      const active = document.activeElement
      if (active === null || active.closest(`[data-block-id="${id}"]`) === null) return false
      return inner === null || active.closest(inner) !== null
    },
    { timeout: WAIT_MS },
    blockId,
    insideSelector ?? null,
  )
}

async function inViewport(page: Page, blockId: string): Promise<boolean> {
  return page.evaluate((id) => {
    const el = document.querySelector(`[data-block-id="${id}"]`)
    if (el === null) return false
    const rect = el.getBoundingClientRect()
    return rect.top < window.innerHeight && rect.bottom > 0
  }, blockId)
}

async function openSearch(page: Page): Promise<void> {
  await page.click('button.wem-dock-toggle[title="搜索"]')
  await page.waitForSelector('input[placeholder="搜索正文…"]', { timeout: WAIT_MS })
}

function contentOf(snapshot: Snapshot, blockId: string): string | undefined {
  return snapshot.document.children.find((block) => block.id === blockId)?.content ?? undefined
}

/** 树的形状（每块的 id 和类型，不管正文）：重块没挂上时读不到正文，对拖放后落盘只对形状 */
type ShapeNode = { id: string; type: string; children?: ShapeNode[] }

function shapeLines(blocks: ReadonlyArray<ShapeNode>, depth = 0): string[] {
  return blocks.flatMap((block) => [
    `${' '.repeat(depth * 2)}${block.id} ${block.type}`,
    ...shapeLines(block.children ?? [], depth + 1),
  ])
}

function domShape(blocks: DomBlock[]): string {
  return shapeLines(blocks).join('\n')
}

async function waitPersistedShape(w: Wem, workspace: string, docId: string, page: Page): Promise<number> {
  const started = Date.now()
  const expected = domShape(await readDomTree(page))
  for (;;) {
    const snapshot = await getSnapshot(w, workspace, docId)
    if (shapeLines(snapshot.document.children).join('\n') === expected) return Date.now() - started
    if (Date.now() - started > WAIT_MS) {
      throw new Error(
        `后端 ${WAIT_MS} ms 内没存成拖放后的结构。期望：\n${expected}\n实际：\n${shapeLines(snapshot.document.children).join('\n')}`,
      )
    }
    await sleep(100)
  }
}

function blockText(blocks: Array<{ id: string; text: string; children: unknown[] }>, blockId: string): string {
  const find = (nodes: Array<{ id: string; text: string; children: unknown[] }>): string | undefined => {
    for (const node of nodes) {
      if (node.id === blockId) return node.text
      const nested = find(node.children as Array<{ id: string; text: string; children: unknown[] }>)
      if (nested !== undefined) return nested
    }
    return undefined
  }
  const text = find(blocks)
  assert.ok(text !== undefined, `页面上找不到块 ${blockId}`)
  return text
}
