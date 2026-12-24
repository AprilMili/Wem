/**
 * 行内格式与链接（node e2e/editor-inline.ts）
 *
 * A. 选中「乙」按 Ctrl+E 包成行内代码，紧接着打一个字：新打的字必须进树、落盘。
 *    旧实现用跳过标记去重，DOM 改完没有 input 事件来清标记，下一次真实输入被吞掉。
 * B. 用浮动工具栏点「清除样式」再打字：工具栏路径的跳过标记同样不能吞下一次输入。
 * C. 工具栏上点「链接」弹出输入框（不再用 window.prompt），填地址确定后正文落盘成行内链接。
 */
import assert from 'node:assert/strict'
import { withWem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  openDocInUi,
  readDomTree,
  setCaret,
  waitSaved,
} from './editor.ts'

const TITLE = '行内格式场景'

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  const { workspace, docId } = await createDocument(w, TITLE)
  await appendBlocks(w, workspace, docId, [
    { id: 'p1', type: 'paragraph', content: '甲乙后' },
    { id: 'p2', type: 'paragraph', content: '丙丁' },
    { id: 'p3', type: 'paragraph', content: '链接文字' },
  ])
  await adoptPersonalSpace(w)
  await openDocInUi(page, TITLE, 3)

  const selectChar = async (blockId: string, offset: number): Promise<void> => {
    await setCaret(page, blockId, offset)
    await page.keyboard.down('Shift')
    await page.keyboard.press('ArrowRight')
    await page.keyboard.up('Shift')
  }
  const blockText = (blockId: string): Promise<string> =>
    page.evaluate((id) => {
      const el = document.querySelector(`[data-block-id="${id}"] [contenteditable="true"]`)
      return el?.textContent ?? ''
    }, blockId)
  const showToolbar = async (): Promise<void> => {
    await page.evaluate(() => document.dispatchEvent(new MouseEvent('mouseup', { bubbles: true })))
    await page.waitForSelector('.wem-inline-toolbar', { timeout: 5_000 })
  }

  // ─── A. Ctrl+E 行内代码后打字落盘 ───
  await selectChar('p1', 1)
  await page.keyboard.down('Control')
  await page.keyboard.press('e')
  await page.keyboard.up('Control')
  await page.waitForFunction(
    () => document.querySelector('[data-block-id="p1"] code')?.textContent === '乙',
    { timeout: 5_000 },
  )
  // 选中行内代码里的「乙」：紧接着的输入直接替换它，DOM 一定会收到 input 事件
  await page.evaluate(() => {
    const editable = document.querySelector('[data-block-id="p1"] [contenteditable="true"]')
    const code = editable?.querySelector('code')
    if (!editable || !code) throw new Error('p1 里没有行内代码')
    const text = [...code.childNodes].find((node) => node.nodeType === Node.TEXT_NODE)
    if (!text) throw new Error('行内代码里找不到文字节点')
    const range = document.createRange()
    range.setStart(text, 0)
    range.setEnd(text, text.textContent?.length ?? 0)
    const selection = window.getSelection()
    if (!selection) throw new Error('拿不到 selection')
    selection.removeAllRanges()
    selection.addRange(range)
  })
  await w.type('戊')
  assert.equal(await blockText('p1'), '甲戊后', '行内格式之后打的字要显示在块里')
  await waitSaved(w, workspace, docId, (s) => s.document.children[0]?.content === '甲`戊`后', 'Ctrl+E 后打字的正文')
  console.log('A  Ctrl+E 行内代码 → 紧接着打字落盘：甲`戊`后 ✓')

  // ─── B. 工具栏「清除样式」后打字落盘 ───
  await selectChar('p2', 1)
  await showToolbar()
  await page.click('.wem-inline-toolbar-btn[title^="清除样式"]')
  await setCaret(page, 'p2', 2)
  await w.type('己')
  assert.equal(await blockText('p2'), '丙丁己', '清除样式之后打的字要显示在块里')
  await waitSaved(w, workspace, docId, (s) => s.document.children[1]?.content === '丙丁己', '工具栏操作后打字的正文')
  console.log('B  工具栏清除样式 → 紧接着打字落盘：丙丁己 ✓')

  // ─── C. 工具栏链接：弹出输入框填地址 ───
  await setCaret(page, 'p3', 0)
  for (let i = 0; i < 4; i++) {
    await page.keyboard.down('Shift')
    await page.keyboard.press('ArrowRight')
    await page.keyboard.up('Shift')
  }
  await showToolbar()
  await page.click('.wem-inline-toolbar-btn[title="链接"]')
  const linkInput = 'input[aria-label="链接地址"]'
  await page.waitForSelector(linkInput, { timeout: 5_000 })
  await page.click(linkInput)
  await page.keyboard.down('Control')
  await page.keyboard.press('a')
  await page.keyboard.up('Control')
  await page.keyboard.type('https://example.com')
  await page.keyboard.press('Enter')
  assert.equal(await blockText('p3'), '链接文字')
  await waitSaved(
    w,
    workspace,
    docId,
    (s) => s.document.children[2]?.content === '[链接文字](https://example.com)',
    '工具栏链接输入后的正文',
  )
  const dom = await readDomTree(page)
  assert.deepEqual(dom.map((block) => block.text), ['甲戊后', '丙丁己', '链接文字'])
  console.log('C  工具栏链接输入框 → 落盘：[链接文字](https://example.com) ✓')
  console.log(`截图    ${await w.shot('inline')}`)
})

console.log(`\n行内格式场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)