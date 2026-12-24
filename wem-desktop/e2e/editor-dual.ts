/**
 * 双窗口同改：node e2e/editor-dual.ts
 *
 * 同一个浏览器开两个页面，都从知识库列表打开同一篇文档（各自一条 /ws 连接、各自的提交队列）。
 * 一边打字，另一边要靠 document.changed 通知重新打开一遍换上新的树。量三段：
 *   打字 → 落盘（正文 300 ms 防抖 + 一次 blocks.update）
 *   落盘 → 另一边页面上看得见
 * 小文档（2 段）和一千段的文档各量一遍。另一边 3 秒内没把新文字画出来的话，把那一页的编辑器关掉重开
 * 再看一次：重开就有，说明通知到了、树也换了，只是文字块的 DOM 没跟着内容刷新。
 * 最后两头同一瞬间各改一段，看谁赢、输的那边怎么表现、最后两边和后端是不是一致。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem, type Wem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  editorNotice,
  getSnapshot,
  openSandboxWorkspace,
  openDocInUi,
  readDomTree,
  setCaret,
  signature,
  waitSaved,
  WAIT_MS,
  type Block,
  type Snapshot,
} from './editor.ts'

const LONG_BLOCKS = 1_000
const PEER_LIMIT_MS = 1_000
const PEER_WATCH_MS = 3_000
/** 一千段的文档重开一遍要整棵树重画，给到 2 秒；1 秒内到没到照样打出来 */
const LONG_PEER_LIMIT_MS = 2_000

const t0 = performance.now()

await withWem(async (w) => {
  const page1 = w.page
  const workspace = await openSandboxWorkspace(w)
  await adoptPersonalSpace(w)
  const page2 = await openSecondPage(w)
  const problems: string[] = []

  // ─── 小文档 ───
  const small = await createDocument(w, '双窗口·小')
  await appendBlocks(w, workspace, small.docId, [
    { id: 'p1', type: 'paragraph', content: '第一段' },
    { id: 'p2', type: 'paragraph', content: '第二段' },
  ])
  await openDocInUi(page1, '双窗口·小', 2)
  await openDocInUi(page2, '双窗口·小', 2)
  assert.deepEqual(signature(await readDomTree(page2)), signature(await readDomTree(page1)), '两个页面打开的应是同一棵树')

  console.log('\n══ 小文档（2 段）══')
  const one = await editAndWatch(w, workspace, small.docId, '双窗口·小', 2, page1, page2, 'p1', '第一段：窗口一改的')
  problems.push(...one.problems)
  const two = await editAndWatch(w, workspace, small.docId, '双窗口·小', 2, page2, page1, 'p2', '第二段：窗口二改的')
  problems.push(...two.problems)

  // ─── 两头同时改 ───
  const before = signature(await readDomTree(page1))
  await setCaret(page1, 'p1', 20)
  await setCaret(page2, 'p2', 20)
  const raced = Date.now()
  await Promise.all([page1.keyboard.type('（窗口一的改动）'), page2.keyboard.type('（窗口二的改动）')])
  await waitSaved(
    w,
    workspace,
    small.docId,
    (snapshot) => snapshot.document.children.some((block) => (block.content ?? '').includes('改动')),
    '同时改动落盘',
  )
  await sleep(1_500)
  const finalSnapshot = await getSnapshot(w, workspace, small.docId)
  const finalLines = signature(finalSnapshot.document.children)
  const dom1 = signature(await readDomTree(page1))
  const dom2 = signature(await readDomTree(page2))
  const notice1 = await editorNotice(page1)
  const notice2 = await editorNotice(page2)
  const textOf = (lines: string[]) => lines.map((line) => JSON.parse(line.slice(line.indexOf('"'))) as string)
  console.log(`\n══ 两头同一瞬间各改一段 ══`)
  console.log(`        后端最终：${textOf(finalLines).join(' / ')}`)
  console.log(`        窗口一界面：${textOf(dom1).join(' / ')}；提示：${notice1 ?? '无'}`)
  console.log(`        窗口二界面：${textOf(dom2).join(' / ')}；提示：${notice2 ?? '无'}`)
  const kept = finalLines.filter((line) => line.includes('改动')).length
  console.log(`        两处改动留下来了 ${kept} 处（${kept === 2 ? '都保住了' : '有一处被「别处改过」冲掉了'}），${Date.now() - raced} ms 后`)
  if (!sameLines(dom1, finalLines)) problems.push(`同时改之后窗口一的界面和后端不一致：${textOf(dom1).join(' / ')} vs ${textOf(finalLines).join(' / ')}`)
  if (!sameLines(dom2, finalLines)) problems.push(`同时改之后窗口二的界面和后端不一致：${textOf(dom2).join(' / ')} vs ${textOf(finalLines).join(' / ')}`)
  assert.equal(before.length, finalLines.length, '同时改不动结构')
  console.log(`截图    ${await w.shot('dual-race')}`)

  // ─── 别处改过（换树）之后本地撤销栈清空：再按 Ctrl+Z 不该把旧内容倒回去 ───
  console.log('\n══ 别处改过之后按 Ctrl+Z ══')
  const contentOf = (snapshot: Snapshot, blockId: string): string | undefined =>
    snapshot.document.children.find((block) => block.id === blockId)?.content
  await page1.bringToFront()
  const p1Now = (await readDomTree(page1)).find((block) => block.id === 'p1')?.text ?? ''
  await setCaret(page1, 'p1', p1Now.length)
  await page1.keyboard.type('（窗口一自留的一笔）')
  const withOwn = `${p1Now}（窗口一自留的一笔）`
  await waitSaved(w, workspace, small.docId, (snapshot) => contentOf(snapshot, 'p1') === withOwn, '窗口一自己打的字')
  // 窗口二再改一段：窗口一收到通知、换成新一版，本地撤销栈跟着清掉
  await page2.bringToFront()
  const p2Now = (await readDomTree(page2)).find((block) => block.id === 'p2')?.text ?? ''
  await setCaret(page2, 'p2', p2Now.length)
  await page2.keyboard.type('（窗口二又改）')
  const withP2 = `${p2Now}（窗口二又改）`
  await waitSaved(w, workspace, small.docId, (snapshot) => contentOf(snapshot, 'p2') === withP2, '窗口二又打的字')
  await page1.waitForFunction(
    (expected) =>
      (document.querySelector('[data-block-id="p2"] > .wem-block-content [contenteditable="true"]')?.textContent ?? '') === expected,
    { timeout: 5_000 },
    withP2,
  )
  await page1.bringToFront()
  await page1.evaluate(() => {
    document.querySelector<HTMLElement>('[data-block-id="p1"] > .wem-block-content [contenteditable="true"]')?.focus()
  })
  const beforeCtrlZ = signature(await readDomTree(page1))
  await page1.keyboard.down('Control')
  await page1.keyboard.press('z')
  await page1.keyboard.up('Control')
  await sleep(500)
  const afterCtrlZ = signature(await readDomTree(page1))
  assert.deepEqual(afterCtrlZ, beforeCtrlZ, '别处改过之后撤销栈已清：Ctrl+Z 不该把窗口一的旧内容倒回去')
  assert.equal(contentOf(await getSnapshot(w, workspace, small.docId), 'p1'), withOwn, '落盘里窗口一自己打的字还在')
  console.log('        窗口一收下窗口二那一版之后撤销栈清空：再按 Ctrl+Z 树没动 ✓')

  // ─── 一千段 ───
  const long = await createDocument(w, '双窗口·长')
  const blocks: Block[] = Array.from({ length: LONG_BLOCKS }, (_, index) => ({
    id: `q${index}`,
    type: 'paragraph',
    content: `第 ${index} 段：` + '长笔记里的一段话，'.repeat(4),
  }))
  await appendBlocks(w, workspace, long.docId, blocks)
  console.log(`\n══ 一千段的文档 ══`)
  await openDocInUi(page1, '双窗口·长', LONG_BLOCKS)
  await openDocInUi(page2, '双窗口·长', LONG_BLOCKS)
  const middle = `q${Math.floor(LONG_BLOCKS / 2)}`
  const three = await editAndWatch(w, workspace, long.docId, '双窗口·长', LONG_BLOCKS, page1, page2, middle, '窗口一在中间一段后面补的字', LONG_PEER_LIMIT_MS)
  problems.push(...three.problems)
  console.log(`截图    ${await w.shot('dual-long')}`)

  assert.deepEqual(problems, [], `双窗口同步有问题：\n${problems.join('\n')}`)
})

console.log(`\n双窗口同改场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

// ─── 步骤 ──────────────────────────────────────────────────────────

interface Watch {
  savedMs: number
  /** 打完最后一个字 → 另一边页面上看得见；没看见是 null */
  peerMs: number | null
  /** 没看见时：重开那一页的编辑器之后看得见吗 */
  afterRemount: boolean | null
  problems: string[]
}

async function editAndWatch(
  w: Wem,
  workspace: string,
  docId: string,
  title: string,
  blocks: number,
  source: Page,
  target: Page,
  blockId: string,
  text: string,
  limitMs = PEER_LIMIT_MS,
): Promise<Watch> {
  const current = (await readDomTree(source)).find((block) => block.id === blockId)?.text
  assert.ok(current !== undefined, `页面上没有块 ${blockId}`)
  // 打字的这一页要在前台：它的渲染排在 rAF 上，后台页的 rAF 是停着的
  await source.bringToFront()
  await setCaret(source, blockId, current.length)
  const full = current + text
  const started = Date.now()
  await source.keyboard.type(text)
  await waitSaved(
    w,
    workspace,
    docId,
    (snapshot) => snapshot.document.children.find((block) => block.id === blockId)?.content === full,
    '一边的打字落盘',
  )
  const savedMs = Date.now() - started
  const shown = (): Promise<boolean> =>
    target.evaluate(
      (id, expected) =>
        (document.querySelector(`[data-block-id="${id}"] > .wem-block-content [contenteditable="true"]`)?.textContent ?? '') === expected,
      blockId,
      full,
    )
  const deadline = Date.now() + PEER_WATCH_MS
  let peerMs: number | null = null
  while (Date.now() < deadline) {
    if (await shown()) {
      peerMs = Date.now() - started
      break
    }
    await sleep(50)
  }
  const problems: string[] = []
  const label = `${title} ${blockId}`
  if (peerMs === null) {
    const stale = (await readDomTree(target)).find((block) => block.id === blockId)?.text
    await remountEditor(target, title, blocks)
    const afterRemount = await shown()
    console.log(
      `${label}  落盘 ${savedMs} ms；另一边 ${PEER_WATCH_MS} ms 内没把新文字画出来（界面上还是 ${JSON.stringify(stale)}）${
        afterRemount ? `，关掉标签重开就有了 ✗（通知到了、树换了，文字块的 DOM 没刷新）` : `，重开也没有 ✗✗`
      }`,
    )
    problems.push(
      afterRemount
        ? `${label}：另一边收到更新后段落 DOM 不刷新，重开标签才看得见`
        : `${label}：另一边连重开都看不到新文字`,
    )
    return { savedMs, peerMs: null, afterRemount, problems }
  }
  console.log(`${label}  落盘 ${savedMs} ms，另一边 ${peerMs} ms 看得见${peerMs <= PEER_LIMIT_MS ? ' ✓' : ` ✗ 超过 1 秒${limitMs > PEER_LIMIT_MS ? '（这篇的上限放到 2 秒）' : ''}`}`)
  if (peerMs > limitMs) problems.push(`${label}：另一边超过 ${limitMs} ms 才更新（${peerMs} ms）`)
  return { savedMs, peerMs, afterRemount: null, problems }
}

/** 关掉当前标签再从知识库列表重开：编辑器卸载重挂，DOM 按后端的树重新生成 */
async function remountEditor(page: Page, title: string, blocks: number): Promise<void> {
  const closed = await page.evaluate(() => {
    const button = document.querySelector<HTMLButtonElement>('button[title="关闭标签"]')
    if (button === null) return false
    button.click()
    return true
  })
  assert.ok(closed, '页面上没有标签的关闭按钮')
  await page.waitForFunction(() => document.querySelector('.wem-editor-root') === null, { timeout: WAIT_MS })
  await openDocInUi(page, title, blocks)
}

function sameLines(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((line, index) => line === b[index])
}

async function openSecondPage(w: Wem): Promise<Page> {
  const browser = w.page.browser()
  assert.ok(browser !== undefined, '拿不到浏览器实例')
  const page = await browser.newPage()
  await page.setViewport({ width: 1440, height: 900 })
  page.on('pageerror', (error) => console.error(`[page 2] 未捕获异常: ${String(error)}`))
  page.on('console', (message) => {
    if (message.type() === 'error') console.error(`[page 2] ${message.text()}`)
  })
  await page.goto(w.origin, { waitUntil: 'load' })
  await page.waitForFunction(
    () => {
      const root = document.getElementById('root')
      return root !== null && root.childElementCount > 0
    },
    { timeout: WAIT_MS },
  )
  await page.evaluate(() => document.fonts.ready)
  return page
}
