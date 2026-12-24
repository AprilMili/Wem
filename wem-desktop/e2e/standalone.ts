/**
 * 单文件 .wemd 场景：node e2e/standalone.ts
 *
 * 一篇不在任何知识库里的 .wemd：在工作台文件树里点开就进块编辑器（按路径 documents.open_file 打开，
 * 改完 documents.save_file 把整棵树写回原文件）；右侧知识库面板说「这篇文档不在知识库里」，从那里
 * 收录进一个知识库（documents.collect），文件移进知识库的文件夹，原来的标签换成知识库里的文档标签。
 */
import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { copyFile, mkdir } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { WAIT_MS, reloadPage, setCaret, type Block, type Snapshot } from './editor.ts'
import { withWem, type Wem } from './harness.ts'

const TITLE = '单篇'
const BEFORE = '原来的正文'
const AFTER = `${BEFORE}改`
const KB_FOLDER = 'WemNotes'

interface WorkspaceInfo {
  id: string
  root: string
  name: string
}

interface DocumentSummary {
  doc_id: string
  title: string
  folder: string
  path: string
}

/**
 * 摆好三样：个人空间那个全局知识库（建一篇源文档，文件就在个人空间目录里）、一个空的工作台知识库
 * WemNotes、以及从全局知识库复制出来放到工作台根上的一篇单文件（在任何知识库的根之外）。
 */
async function arrange(w: Wem): Promise<{ personal: string; loose: string; kbWorkspace: string; kbRoot: string }> {
  const personal = path.join(w.dataDir, 'space')
  await mkdir(personal, { recursive: true })
  const { workspace: global } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', { path: personal })
  const { document: source } = await w.rpc<{ document: { id: string } }>('documents.create', {
    workspace: global.id,
    title: TITLE,
  })
  await w.rpc('blocks.insert', {
    workspace: global.id,
    doc_id: source.id,
    block: { id: 'p1', type: 'paragraph', content: BEFORE } satisfies Block,
  })

  const kbRoot = path.join(w.workspaceDir, KB_FOLDER)
  await mkdir(kbRoot, { recursive: true })
  const { workspace: kb } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', { path: kbRoot })

  const loose = path.join(w.workspaceDir, `${TITLE}.wemd`)
  await copyFile(path.join(personal, `${TITLE}.wemd`), loose)
  return { personal, loose, kbWorkspace: kb.id, kbRoot }
}

/** 个人空间路径和工作台选中的文件夹写进 localStorage：重载后页面照它开全局知识库、列工作台的文件 */
async function setFolders(page: Page, personalDir: string, dir: string): Promise<void> {
  await page.evaluate(
    (value) => {
      localStorage.setItem('wem-folders', JSON.stringify({ state: value, version: 0 }))
    },
    { personalDir, dir, recent: [dir] },
  )
}

/** 左活动栏切到「工作台」（文件视图），等文件树里出现那个单文件 */
async function openWorkbenchAndWaitFile(page: Page, loose: string): Promise<void> {
  await page.waitForFunction(
    () => [...document.querySelectorAll('button')].some((b) => b.title.startsWith('工作台')),
    { timeout: WAIT_MS },
  )
  await page.evaluate(() => {
    const button = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.title.startsWith('工作台'))
    button?.click()
  })
  await page.waitForFunction(
    (target) => [...document.querySelectorAll('button')].some((b) => b.title.startsWith(target)),
    { timeout: WAIT_MS },
    loose,
  )
}

async function clickButtonWithTitlePrefix(page: Page, prefix: string): Promise<void> {
  await page.evaluate((target) => {
    const button = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.title.startsWith(target))
    if (button === undefined) throw new Error(`页面上没有 title 以「${target}」开头的按钮`)
    button.click()
  }, prefix)
}

/** 等块编辑器把这一篇画出来：标题和块个数都对上 */
async function waitEditor(page: Page, title: string, blockId: string): Promise<void> {
  try {
    await page.waitForFunction(
      (expectedTitle, id) => {
        const root = document.querySelector('.wem-editor-root')
        if (root === null || root.classList.contains('wem-editor-loading')) return false
        const input = document.querySelector('.wem-editor-title') as HTMLInputElement | null
        return input?.value === expectedTitle && document.querySelector(`[data-block-id="${id}"]`) !== null
      },
      { timeout: WAIT_MS },
      title,
      blockId,
    )
  } catch (error) {
    const state = await page.evaluate(() => ({
      titles: [...document.querySelectorAll('.wem-editor-title')].map((input) => (input as HTMLInputElement).value),
      blocks: document.querySelectorAll('.wem-block-tree [data-block-id]').length,
      text: document.body.textContent?.slice(0, 400) ?? '',
    }))
    throw new Error(`编辑器 ${WAIT_MS} ms 内没画出「${title}」，页面现状：${JSON.stringify(state)}`, { cause: error })
  }
}

/** 等右侧知识库面板里出现这段话 */
async function waitTextInPanel(page: Page, text: string): Promise<void> {
  await page.waitForFunction(
    (needle) => document.body.textContent?.includes(needle) === true,
    { timeout: WAIT_MS },
    text,
  )
}

async function openKnowledgePanel(page: Page): Promise<void> {
  await page.evaluate(() => {
    const collapse = document.querySelector<HTMLButtonElement>('button[title="收起右侧边栏"]')
    const panel = collapse?.parentElement?.parentElement
    if (panel !== undefined && panel !== null && panel.getBoundingClientRect().width >= 10) return
    document.querySelector<HTMLButtonElement>('button[title^="知识库"]')?.click()
  })
}

/** 等文件存成：整棵树走 documents.open_file 读回来，第一块正文对上 */
async function waitFileContent(w: Wem, loose: string, expected: string): Promise<Snapshot> {
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const snapshot = await w.rpc<Snapshot>('documents.open_file', { path: loose })
    if (snapshot.document.children[0]?.content === expected) return snapshot
    if (Date.now() > deadline) {
      throw new Error(
        `单文件 ${WAIT_MS} ms 内没存成「${expected}」，现在是：${JSON.stringify(snapshot.document.children[0])}`,
      )
    }
    await sleep(100)
  }
}

/** 等知识库里出现收录进去的那一篇 */
async function waitCollected(w: Wem, workspace: string, title: string): Promise<DocumentSummary> {
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const { documents } = await w.rpc<{ documents: DocumentSummary[] }>('documents.list', { workspace })
    const hit = documents.find((doc) => doc.title === title)
    if (hit !== undefined) return hit
    if (Date.now() > deadline) {
      throw new Error(`知识库 ${WAIT_MS} ms 内没有出现收录的「${title}」，现有：${JSON.stringify(documents)}`)
    }
    await sleep(100)
  }
}

await withWem(async (w) => {
  const { personal, loose, kbWorkspace, kbRoot } = await arrange(w)
  console.log(`单文件  ${loose}（不在任何知识库里）；收录目标 ${kbRoot}`)

  await setFolders(w.page, personal, w.workspaceDir)
  await reloadPage(w.page)

  // ─── 1. 从工作台文件树点开单文件：进块编辑器 ───
  await openWorkbenchAndWaitFile(w.page, loose)
  await clickButtonWithTitlePrefix(w.page, loose)
  await waitEditor(w.page, TITLE, 'p1')
  console.log('文件树  点开 .wemd，笔记标签里打开了块编辑器')

  // ─── 2. 改正文：整棵树存回原文件 ───
  await setCaret(w.page, 'p1', BEFORE.length)
  await w.type('改')
  const saved = await waitFileContent(w, loose, AFTER)
  assert.equal(saved.document.title, TITLE, '标题不变')
  console.log(`保存  documents.save_file 把改后的树写回原文件（版本 ${saved.version}）`)

  // ─── 3. 右侧面板：这篇文档不在知识库里 + 收录入口 ───
  await openKnowledgePanel(w.page)
  await waitTextInPanel(w.page, '这篇文档不在知识库里')
  await w.page.evaluate(() => {
    const button = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) =>
      b.textContent?.includes('收录到知识库…'),
    )
    if (button === undefined) throw new Error('面板里没有「收录到知识库…」按钮')
    button.click()
  })
  await w.page.waitForFunction(() => document.querySelector('[role="dialog"]') !== null, { timeout: WAIT_MS })
  await w.page.evaluate((folder) => {
    const dialog = document.querySelector('[role="dialog"]')
    if (dialog === null) throw new Error('收录弹框没开')
    const row = [...dialog.querySelectorAll<HTMLButtonElement>('button')].find((b) =>
      b.textContent?.includes(folder),
    )
    if (row === undefined) throw new Error(`收录弹框的知识库列表里没有「${folder}」`)
    row.click()
  }, KB_FOLDER)
  await w.page.evaluate(() => {
    const dialog = document.querySelector('[role="dialog"]')
    const submit = dialog?.querySelector<HTMLButtonElement>('button[type="submit"]')
    if (submit === undefined || submit === null) throw new Error('收录弹框里没有提交按钮')
    submit.click()
  })
  const collected = await waitCollected(w, kbWorkspace, TITLE)
  assert.equal(collected.folder, '', '落在知识库的根上')
  assert.equal(collected.path, `${TITLE}.wemd`, '文件名按标题定')
  assert.equal(existsSync(loose), false, '原文件被移进了知识库')
  console.log(`收录  documents.collect 把文件移进 ${kbRoot}，docId 落成 ${collected.doc_id}`)

  // ─── 4. 标签换成知识库里的文档：照常编辑它 ───
  await waitEditor(w.page, TITLE, 'p1')
  await w.page.waitForFunction(
    (title) => [...document.querySelectorAll('button')].some((b) => b.title === title),
    { timeout: WAIT_MS },
    `${TITLE}.wemd`,
  )
  console.log('标签  换成知识库里的文档标签，文档树里列出收录的这一篇')
  console.log(`截图  ${await w.shot('standalone')}`)
})
