/**
 * 单文件 .wemd 场景：node e2e/standalone.ts
 *
 * 一篇不在任何知识库里的 .wemd：在工作台文件树里点开就进块编辑器（按路径 documents.open_file 打开，
 * 改完 documents.save_file 把整棵树写回原文件）。
 */
import assert from 'node:assert/strict'
import { copyFile, mkdir } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { WAIT_MS, reloadPage, setCaret, type Block, type Snapshot } from './editor.ts'
import { withWem, type Wem } from './harness.ts'

const TITLE = '单篇'
const BEFORE = '原来的正文'
const AFTER = `${BEFORE}改`

interface WorkspaceInfo {
  id: string
  root: string
  name: string
}

/**
 * 摆好两样：个人空间那个全局知识库（建一篇源文档，文件就在个人空间目录里）、以及从它复制出来
 * 放到工作台根上的一篇单文件（在任何知识库的根之外）。
 */
async function arrange(w: Wem): Promise<{ personal: string; loose: string }> {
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

  const loose = path.join(w.workspaceDir, `${TITLE}.wemd`)
  await copyFile(path.join(personal, `${TITLE}.wemd`), loose)
  return { personal, loose }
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
    { timeout: WAIT_MS, polling: 200 },
  )
  await page.evaluate(() => {
    // 点当前项是折叠：只在它不是当前项时点
    const button = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.title.startsWith('工作台'))
    if (button !== undefined && button.getAttribute('aria-current') !== 'page') button.click()
  })
  const name = path.basename(loose)
  // 树行是 role=treeitem 的 div，名字在 aria-label 上；按间隔轮询（页面 rAF 会停摆）
  await page.waitForFunction(
    (target) =>
      [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].some(
        (row) => row.getClientRects().length > 0 && row.getAttribute('aria-label') === target,
      ),
    { timeout: WAIT_MS, polling: 200 },
    name,
  )
}

async function clickTreeFile(page: Page, name: string): Promise<void> {
  await page.evaluate((target) => {
    const row = [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].find(
      (item) => item.getClientRects().length > 0 && item.getAttribute('aria-label') === target,
    )
    if (row === undefined) throw new Error(`文件树里没有「${target}」`)
    row.click()
  }, name)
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

await withWem(async (w) => {
  const { personal, loose } = await arrange(w)
  console.log(`单文件  ${loose}（不在任何知识库里）`)

  await setFolders(w.page, personal, w.workspaceDir)
  await reloadPage(w.page)

  // ─── 1. 从工作台文件树点开单文件：进块编辑器 ───
  await openWorkbenchAndWaitFile(w.page, loose)
  await clickTreeFile(w.page, path.basename(loose))
  await waitEditor(w.page, TITLE, 'p1')
  console.log('文件树  点开 .wemd，笔记标签里打开了块编辑器')

  // ─── 2. 改正文：整棵树存回原文件 ───
  await setCaret(w.page, 'p1', BEFORE.length)
  await w.type('改')
  const saved = await waitFileContent(w, loose, AFTER)
  assert.equal(saved.document.title, TITLE, '标题不变')
  console.log(`保存  documents.save_file 把改后的树写回原文件（版本 ${saved.version}）`)
  console.log(`截图  ${await w.shot('standalone')}`)
})
