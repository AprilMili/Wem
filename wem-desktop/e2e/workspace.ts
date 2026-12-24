/**
 * 工作空间场景：node e2e/workspace.ts
 *
 * 打开一个文件夹成为工作空间，建一篇文档。页面比工作空间先打开，知识库列表要靠 document.changed
 * 重新列一遍才看得见它。点开列表里那一篇，在编辑器里用输入法上屏打一段中文，按回车另起一块，再打
 * 一行；等后端存下来的树和打进去的一样，截图。
 *
 * 知识库工作空间跟着个人空间路径走，所以先把沙箱文件夹设成个人空间再重载页面（editor.ts 的
 * adoptPersonalSpace）；建文档走 RPC 直连 daemon。
 */
import assert from 'node:assert/strict'
import { withWem } from './harness.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  createDocument,
  openDocInUi,
  readDomTree,
  signature,
  waitForSavedTree,
} from './editor.ts'

const TITLE = '工作空间场景'
const FIRST = '这是第一段中文，用输入法上屏。'
const SECOND = '回车之后的第二行。'

const t0 = performance.now()

await withWem(async (w) => {
  // ─── 1. 打开工作空间、建文档 ───
  const { workspace, docId } = await createDocument(w, TITLE)
  await appendBlocks(w, workspace, docId, [{ id: 'p1', type: 'paragraph', content: '' }])
  console.log(`工作空间  沙箱文件夹 ${w.workspaceDir}，句柄 ${workspace}`)
  console.log(`      文档 ${docId}「${TITLE}」`)

  // ─── 2. 重载后知识库列表里有它 ───
  await adoptPersonalSpace(w)
  console.log('侧栏  重载后知识库工作空间按个人空间路径打开，列表里有那一篇文档')
  console.log(`截图  ${await w.shot('workspace-sidebar')}`)

  // ─── 3. 打开它、打字 ───
  await openDocInUi(w.page, TITLE, 1)
  await w.page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[data-block-id="p1"] [contenteditable="true"]')
    if (el === null) throw new Error('页面上没有第一个段落')
    el.focus()
  })
  await w.commitText(FIRST)
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(() => document.querySelectorAll('.wem-paragraph').length === 2)
  await w.commitText(SECOND)
  console.log('输入  上屏「' + FIRST + '」，回车，再上屏「' + SECOND + '」')

  // ─── 4. 后端存下来的 ───
  const snapshot = await waitForSavedTree(
    w,
    workspace,
    docId,
    signature(await readDomTree(w.page)),
    '打进去的两段',
  )
  const texts = snapshot.document.children.map((block) => block.content)
  assert.deepEqual(texts, [FIRST, SECOND], '后端存下来的应是打进去的两段')
  console.log(`落盘  版本 ${snapshot.version.slice(0, 12)}…，根下的块：${JSON.stringify(texts)}`)

  // ─── 5. 截图 ───
  const file = await w.shot('workspace-editor')
  console.log(`截图  ${file}`)
  const visible = await w.page.evaluate(() => document.body.innerText)
  console.log(`首屏  ${visible.split('\n').map((l) => l.trim()).filter(Boolean).slice(0, 10).join(' | ')}`)
})

console.log(`\n工作空间场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)
