/**
 * 撤销：node e2e/editor-undo.ts
 *
 * 五步改动，正文和结构交替：
 *   1. 在「甲」后面键入「丁」       → 甲丁 / 乙 / 丙          （正文）
 *   2. 回车                         → 甲丁 / （空）/ 乙 / 丙   （结构：拆块）
 *   3. 在新块里键入「戊」           → 甲丁 / 戊 / 乙 / 丙      （正文）
 *   4. Home + Backspace 并进前一块   → 甲丁戊 / 乙 / 丙         （结构：并块）
 *   5. 末尾键入「己」               → 甲丁戊己 / 乙 / 丙       （正文）
 * 每一步做完记下界面的树（连块 id），等后端存成一样。然后 Ctrl+Z 五次，每撤一次界面和后端都要回到
 * 那一步之前的样子（连 id 都一样：拆出来的块撤掉再重做还是同一个 id）；第六次 Ctrl+Z 栈空了，
 * 什么都不该动；再 Ctrl+Y 五次重做回去。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import { withWem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  editorNotice,
  openDocInUi,
  readDomTree,
  redo,
  setCaret,
  signature,
  undo,
  waitForDom,
  waitForSavedTree,
} from './editor.ts'

const TITLE = '撤销场景'
/** 正文改动 800 ms 内连着打的会并成一条撤销，步骤之间停够这个时间 */
const STEP_GAP_MS = 900

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  const { workspace, docId } = await createDocument(w, TITLE)
  await appendBlocks(w, workspace, docId, [
    { id: 'p1', type: 'paragraph', content: '甲' },
    { id: 'p2', type: 'paragraph', content: '乙' },
    { id: 'p3', type: 'paragraph', content: '丙' },
  ])
  await adoptPersonalSpace(w)
  await openDocInUi(page, TITLE, 3)

  // 每一步做完的样子；states[0] 是改动之前
  const states: string[][] = []
  const step = async (label: string, expectedTexts: string[], act: () => Promise<void>): Promise<void> => {
    await act()
    const lines = signature(await readDomTree(page))
    assert.deepEqual(
      lines.map((line) => JSON.parse(line.slice(line.indexOf('"'))) as string),
      expectedTexts,
      `步骤「${label}」之后界面上的段落应是 ${expectedTexts.join(' / ')}`,
    )
    await waitForSavedTree(w, workspace, docId, lines, `步骤「${label}」`)
    states.push(lines)
    console.log(`步骤 ${states.length}  ${label.padEnd(16)} → ${expectedTexts.join(' / ')}，已落盘`)
    await sleep(STEP_GAP_MS)
  }

  states.push(signature(await readDomTree(page)))
  console.log(`步骤 0  打开              → 甲 / 乙 / 丙`)
  await step('键入「丁」', ['甲丁', '乙', '丙'], async () => {
    await setCaret(page, 'p1', 1)
    await w.type('丁')
  })
  await step('回车拆块', ['甲丁', '', '乙', '丙'], async () => {
    await page.keyboard.press('Enter')
  })
  await step('新块键入「戊」', ['甲丁', '戊', '乙', '丙'], async () => {
    await w.type('戊')
  })
  await step('并进前一块', ['甲丁戊', '乙', '丙'], async () => {
    await page.keyboard.press('Home')
    await page.keyboard.press('Backspace')
  })
  await step('末尾键入「己」', ['甲丁戊己', '乙', '丙'], async () => {
    await page.keyboard.press('End')
    await w.type('己')
  })
  assert.equal(states.length, 6)
  console.log(`截图    ${await w.shot('undo-before')}`)

  // ─── 撤销五次 ───
  const undoMs: number[] = []
  for (let index = states.length - 1; index > 0; index--) {
    const started = Date.now()
    await undo(page)
    await waitForDom(page, states[index - 1]!, `撤销回第 ${index - 1} 步`)
    await waitForSavedTree(w, workspace, docId, states[index - 1]!, `撤销回第 ${index - 1} 步`)
    undoMs.push(Date.now() - started)
    const texts = textsOf(states[index - 1]!)
    console.log(`撤销 ${states.length - index}  回到第 ${index - 1} 步：${texts.join(' / ')}，界面和落盘都对，${undoMs.at(-1)} ms`)
  }
  // 栈空了再撤：什么都不该动
  await undo(page)
  await sleep(300)
  assert.deepEqual(signature(await readDomTree(page)), states[0], '栈空时 Ctrl+Z 不该动树')
  assert.equal(await editorNotice(page), null, '栈空时也不该报错')
  await waitForSavedTree(w, workspace, docId, states[0]!, '栈空时的 Ctrl+Z')
  console.log(`撤销 6  栈已空：树没动 ✓`)

  // ─── 重做五次 ───
  const redoMs: number[] = []
  for (let index = 1; index < states.length; index++) {
    const started = Date.now()
    await redo(page)
    await waitForDom(page, states[index]!, `重做到第 ${index} 步`)
    await waitForSavedTree(w, workspace, docId, states[index]!, `重做到第 ${index} 步`)
    redoMs.push(Date.now() - started)
    console.log(`重做 ${index}  到第 ${index} 步：${textsOf(states[index]!).join(' / ')}，界面和落盘都对，${redoMs.at(-1)} ms`)
  }
  assert.equal(await editorNotice(page), null)
  console.log(`        撤销每次 ${undoMs.join(' / ')} ms；重做每次 ${redoMs.join(' / ')} ms（含轮询落盘的 100 ms 粒度）`)
  console.log(`截图    ${await w.shot('undo-redone')}`)
})

console.log(`\n撤销场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

/** 签名每行是「缩进 + 类型 + id + JSON 文字」，只取文字 */
function textsOf(lines: string[]): string[] {
  return lines.map((line) => JSON.parse(line.slice(line.indexOf('"'))))
}