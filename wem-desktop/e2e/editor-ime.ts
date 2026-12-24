/**
 * 输入法连打：node e2e/editor-ime.ts
 *
 * 一段空段落里连续 24 次输入法上屏（w.commitText：先以 composition 呈现整段，再一次提交），中间夹着
 * 逐字键入的英文，每 8 次按一下回车另起一块——中文用户写长文的节奏，事件序列和逐字符键入不同
 * （见 harness.ts 的 commitText）。量每次上屏：
 * - 发出 → 页面上看得见（CDP 往返加浏览器处理）；
 * - compositionend → 下一帧开始：编辑器处理函数本身的耗时（domToMarkdown、改树、排渲染）；
 * - 渲染那一帧的长度；上屏后 100 ms 内最长的一帧。
 * 最后逐字比对：界面上每一段 = 送进去的全文；停手 300 ms 后后端存的也一样。
 */
import assert from 'node:assert/strict'
import { withWem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  installInputProbe,
  openDocInUi,
  readDomTree,
  setCaret,
  signature,
  startFrameRecorder,
  stats,
  stopFrameRecorder,
  takeInputProbe,
  waitForSavedTree,
  type Frame,
  type InputSample,
  WAIT_MS,
} from './editor.ts'

const COMMITS = 24
const FRAME_WINDOW_MS = 100

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  const { workspace, docId } = await createDocument(w, '输入法连打')
  await appendBlocks(w, workspace, docId, [{ id: 'p1', type: 'paragraph', content: '' }])
  await adoptPersonalSpace(w)
  await openDocInUi(page, '输入法连打', 1)
  await setCaret(page, 'p1', 0)
  await installInputProbe(page)
  await startFrameRecorder(page)

  // 界面上该有的每一段文字，随着上屏、键入、回车一步步算出来
  const expected: string[] = ['']
  const commits: Array<{ index: number; sent: number; visibleMs: number }> = []
  const splits: Array<{ index: number; ms: number }> = []
  for (let index = 0; index < COMMITS; index++) {
    const text = `第${index + 1}句：输入法连打的一段中文，带「引号」、省略号……和 English words，序号 ${index + 1}。`
    const sent = Date.now()
    await w.commitText(text)
    await page.waitForFunction(
      (length) => (document.activeElement?.textContent ?? '').length >= length,
      { timeout: WAIT_MS },
      expected.at(-1)!.length + text.length,
    )
    commits.push({ index, sent, visibleMs: Date.now() - sent })
    expected[expected.length - 1] += text

    // 奇数次上屏后面紧跟着逐字键入（实体键盘的 keydown / keypress / keyup，没有 composition）
    if (index % 2 === 1) {
      const typed = ` then typed ${index}`
      await w.type(typed)
      expected[expected.length - 1] += typed
    }
    // 每 8 次回车另起一块：回车是同步改树的，等焦点挪进新的空段落再继续
    if (index % 8 === 7 && index < COMMITS - 1) {
      const pressed = Date.now()
      await page.keyboard.press('Enter')
      expected.push('')
      try {
        await page.waitForFunction(
          (count) =>
            document.querySelectorAll('.wem-paragraph').length === count &&
            (document.activeElement?.textContent ?? '').length === 0,
          { timeout: WAIT_MS },
          expected.length,
        )
      } catch (error) {
        const state = await page.evaluate(() => ({
          paragraphs: [...document.querySelectorAll('.wem-paragraph')].map((el) => el.textContent),
          active: document.activeElement?.className ?? null,
          activeText: document.activeElement?.textContent ?? null,
          activeBlock: document.activeElement?.closest('[data-block-id]')?.getAttribute('data-block-id') ?? null,
          notice: document.querySelector('.wem-editor-root [role="status"]')?.textContent ?? null,
        }))
        throw new Error(`回车后焦点没有落进新的空段落，页面现状：${JSON.stringify(state)}`, { cause: error })
      }
      splits.push({ index, ms: Date.now() - pressed })
    }
  }
  const frames = await stopFrameRecorder(page)
  const inputs = await takeInputProbe(page)
  assert.equal(inputs.length, COMMITS, '每一次上屏都该被探针记到')

  // ─── 一字不丢 ───
  const dom = await readDomTree(page)
  const domTexts = dom.map((block) => block.text)
  assert.deepEqual(domTexts, expected, '界面上每一段的文字应和送进去的全文一字不差')
  const before = await waitForSavedTree(
    w,
    workspace,
    docId,
    signature(dom),
    '输入法连打的全文',
  )
  assert.equal(before.document.children.length, expected.length)
  console.log(`\n内容    ${expected.length} 段、共 ${expected.reduce((sum, text) => sum + text.length, 0)} 字：界面、后端存档都和送进去的全文一字不差`)
  for (const [index, text] of expected.entries()) {
    console.log(`        第 ${index + 1} 段（${text.length} 字）：${JSON.stringify(text.length > 40 ? `${text.slice(0, 40)}…` : text)}`)
  }

  // ─── 延迟 ───
  console.log(`\n延迟    ${COMMITS} 次上屏`)
  console.log(`        发出 → 页面上看得见（CDP 往返）：${stats(commits.map((commit) => commit.visibleMs))}`)
  console.log(`        compositionend → 下一帧开始（处理函数）：${stats(handlerMs(inputs))}`)
  console.log(`        渲染那一帧的长度：${stats(renderFrameMs(inputs))}`)
  console.log(`        上屏后 ${FRAME_WINDOW_MS} ms 内最长的一帧：${stats(longestFrames(inputs, frames))}`)
  console.log(`        回车另起一块（${splits.length} 次）：${stats(splits.map((split) => split.ms))}`)
  console.log(`        逐条（看得见 / 处理函数 / 渲染帧 / 最长帧，ms）：`)
  for (const commit of commits) {
    const input = inputs[commit.index]!
    const parts = [
      commit.visibleMs.toFixed(0),
      (handlerOf(input) ?? Number.NaN).toFixed(1),
      (renderFrameOf(input) ?? Number.NaN).toFixed(1),
      (longestAfter(input, frames) ?? Number.NaN).toFixed(0),
    ]
    console.log(`          上屏 ${String(commit.index + 1).padStart(2)}：${parts.join(' / ')}`)
  }
  console.log(`截图    ${await w.shot('ime-final')}`)
})

console.log(`\n输入法连打场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

// ─── 归并 ──────────────────────────────────────────────────────────

function handlerOf(input: InputSample): number | null {
  return input.firstFrame === null ? null : input.firstFrame - input.compositionEnd
}

function renderFrameOf(input: InputSample): number | null {
  return input.firstFrame === null || input.secondFrame === null ? null : input.secondFrame - input.firstFrame
}

function longestAfter(input: InputSample, frames: Frame[]): number | null {
  const within = frames.filter((frame) => frame.at >= input.at && frame.at <= input.at + FRAME_WINDOW_MS)
  return within.length === 0 ? null : Math.max(...within.map((frame) => frame.dt))
}

function handlerMs(inputs: InputSample[]): number[] {
  return inputs.map(handlerOf).filter((value): value is number => value !== null)
}

function renderFrameMs(inputs: InputSample[]): number[] {
  return inputs.map(renderFrameOf).filter((value): value is number => value !== null)
}

function longestFrames(inputs: InputSample[], frames: Frame[]): number[] {
  return inputs.map((input) => longestAfter(input, frames)).filter((value): value is number => value !== null)
}
