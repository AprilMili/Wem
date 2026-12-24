/**
 * 列表缩进持久化：node e2e/editor-indent.ts
 *
 * 列表第二项按 Tab 缩到第一项下面：前端新建一个子列表、把这一项挪进去，两步都排进提交队列。
 * 等后端存成一样之后刷新页面、重新从知识库列表打开这篇文档，缩进还在——树的形状一样，
 * 界面上第二项比第一项靠右一档。然后：
 *   - 第三项 Tab 一次是并进已有的子列表（不另建）；
 *   - Shift+Tab 把第三项提回外层、再把第二项提回来，每一步都刷新重开核对。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem, type Wem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  openDocInUi,
  readDomTree,
  reloadPage,
  setCaret,
  signature,
  waitForDom,
  waitForSavedTree,
} from './editor.ts'

const TITLE = '缩进持久化'

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  const { workspace, docId } = await createDocument(w, TITLE)
  await appendBlocks(w, workspace, docId, [
    {
      id: 'l1',
      type: 'list',
      props: { ordered: false },
      children: [
        { id: 'i1', type: 'list_item', content: '项一' },
        { id: 'i2', type: 'list_item', content: '项二' },
        { id: 'i3', type: 'list_item', content: '项三' },
      ],
    },
    { id: 'p1', type: 'paragraph', content: '列表后面的段落' },
  ])
  await adoptPersonalSpace(w)
  // 一个列表、三项、一个段落
  const total = 5
  await openDocInUi(page, TITLE, total)
  const flat = signature(await readDomTree(page))
  assert.equal(flat.length, 5)
  console.log(`打开    三项平铺；项一、项二的文字左缘相差 ${await indentGap(page, 'i1', 'i2')} px`)

  // ─── Tab：项二缩到项一下面 ───
  await setCaret(page, 'i2', 0)
  await page.keyboard.press('Tab')
  const nested = await settled(w, workspace, docId, '项二缩进之后')
  assert.equal(nested.filter((line) => line.includes('list ')).length, 2, '缩进后该多出一个子列表')
  const nestedListId = idOf(nestedListLine(nested)!)
  const gap = await indentGap(page, 'i1', 'i2')
  assert.ok(gap > 16, `缩进后项二该比项一靠右一档，现在只差 ${gap} px`)
  console.log(`Tab     项二缩到项一下面（新建子列表 ${nestedListId}），项二比项一靠右 ${gap} px，已落盘`)

  // ─── 刷新重开 ───
  await reloadPage(page)
  await openDocInUi(page, TITLE, total + 1)
  await waitForDom(page, nested, '刷新重开')
  const reopenedGap = await indentGap(page, 'i1', 'i2')
  assert.ok(reopenedGap > 16, `刷新后缩进该还在，现在项二只比项一靠右 ${reopenedGap} px`)
  console.log(`刷新    重开文档：子列表 ${nestedListId} 还在，项二比项一靠右 ${reopenedGap} px ✓`)
  console.log(`截图    ${await w.shot('indent-reopened')}`)

  // ─── Tab：项三并进已有的子列表 ───
  await setCaret(page, 'i3', 0)
  await page.keyboard.press('Tab')
  const joined = await settled(w, workspace, docId, '项三并进子列表')
  assert.equal(joined.filter((line) => line.includes('list ')).length, 2, '并进已有子列表，不该再建一个')
  assert.deepEqual(childrenOf(joined, nestedListId), ['i2', 'i3'])
  console.log(`Tab     项三并进同一个子列表（没有另建）：子列表里是 i2、i3，已落盘`)

  // ─── Shift+Tab：项三提回外层 ───
  await setCaret(page, 'i3', 0)
  await outdent(page)
  const lifted = await settled(w, workspace, docId, '项三提回外层')
  assert.deepEqual(childrenOf(lifted, 'l1'), ['i1', 'i3'], '项三该提到外层项一的后面')
  assert.deepEqual(childrenOf(lifted, nestedListId), ['i2'])
  console.log(`Shift+Tab  项三提回外层：外层 i1、i3（i2 还在子列表里），已落盘`)

  // ─── Shift+Tab：项二也提回来 ───
  await setCaret(page, 'i2', 0)
  await outdent(page)
  const outdented = await settled(w, workspace, docId, '项二提回外层')
  assert.deepEqual(childrenOf(outdented, 'l1'), ['i1', 'i2', 'i3'])
  console.log(`Shift+Tab  项二提回外层：外层 i1、i2、i3`)
  const leftover = nestedListLine(outdented)
  console.log(
    leftover === undefined
      ? `        子列表随着最后一项离开一起没了 ✓`
      : `        注意：子列表 ${idOf(leftover)} 一项不剩，还留在项一下面（空列表块残留）`,
  )

  // ─── 再刷新一次 ───
  await reloadPage(page)
  await openDocInUi(page, TITLE, leftover === undefined ? total : total + 1)
  await waitForDom(page, outdented, '再刷新重开')
  console.log(`刷新    再重开：树的形状和刷新前一样 ✓`)
  console.log(`截图    ${await w.shot('indent-final')}`)
})

console.log(`\n缩进持久化场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

async function outdent(page: Page): Promise<void> {
  await page.keyboard.down('Shift')
  await page.keyboard.press('Tab')
  await page.keyboard.up('Shift')
}

/** 等界面稳定下来（两帧）并和后端对上，交回签名 */
async function settled(w: Wem, workspace: string, docId: string, what: string): Promise<string[]> {
  await sleep(200)
  const lines = signature(await readDomTree(w.page))
  await waitForSavedTree(w, workspace, docId, lines, what)
  return lines
}

/** 签名里缩进过的那个列表块（子列表） */
function nestedListLine(lines: string[]): string | undefined {
  return lines.find((line) => /^\s+list /.test(line))
}

function idOf(line: string): string {
  return line.trim().split(' ')[1]!
}

/** 签名里某个块直接孩子的 id，按顺序 */
function childrenOf(lines: string[], parentId: string): string[] {
  const start = lines.findIndex((line) => line.includes(` ${parentId} `))
  if (start < 0) return []
  const depth = lines[start]!.length - lines[start]!.trimStart().length
  const children: string[] = []
  for (const line of lines.slice(start + 1)) {
    const lineDepth = line.length - line.trimStart().length
    if (lineDepth <= depth) break
    if (lineDepth === depth + 2) children.push(line.trim().split(' ')[1]!)
  }
  return children
}

/** 两块文字左缘的差：嵌套一档的列表项靠右 1.65em（约 26 px） */
async function indentGap(page: Page, outerId: string, innerId: string): Promise<number> {
  return page.evaluate(
    (outer, inner) => {
      const left = (id: string): number =>
        document.querySelector(`[data-block-id="${id}"] > .wem-block-content [contenteditable="true"]`)?.getBoundingClientRect().left ?? Number.NaN
      return Math.round(left(inner) - left(outer))
    },
    outerId,
    innerId,
  )
}