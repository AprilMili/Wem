/**
 * 交互回归场景：node e2e/interactions.ts
 *
 * 覆盖这次打磨的交互面：
 * 1. 文件树：懒加载（没展开的目录不拉）、展开/折叠、WS 重连后展开着的子目录跟着刷新（新文件出现）、二进制置灰只给说明；
 * 2. 左栏工作台知识库区块：列出工作台里的库、文件树隐掉库根、折叠状态跨视图保留、文档树文件夹（新建多级 / 在文件夹里新建文档 /
 *    文件夹可折叠 / 非空禁删说明原因 / 删空文件夹）；右侧只管全局知识库、面板标题是全局库自己的名字；初始化弹框
 *    （焦点在框内、空名字报错、Esc 关闭并归还焦点）；
 * 3. 设置：分类切换不丢草稿、保存前校验报错可见、面板内容没有横向溢出、语音 / 个人空间校验提示、外观主题切换、
 *    Esc 关闭并把焦点还回设置按钮；
 * 4. 命令面板：打开后焦点在输入框、Tab 不跑出面板、上下键换高亮、无匹配时回车不乱跑、Esc 关闭（含焦点不在面板里）并归还焦点、
 *    回车执行「对话」命令并关闭面板；
 * 5. 切换工作台：旧工作台的知识库关掉、新区块只列新库、活动旧标签按根懒重开。
 *
 * 纯浏览器跑（不经 Electron）：打开文件夹 / 初始化到磁盘这类只经 preload 的动作（个人空间浏览、真的建目录）不点。
 */
import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

interface Match {
  text?: string
  textIncludes?: string
  /** 可访问名（aria-label 优先，没有就是按钮文字）：图标钮按它找 */
  name?: string
  nameIncludes?: string
  title?: string
  titleStartsWith?: string
  baseRoot?: string
  /** 只在某个容器里找（弹层选项和文件树里同名的按钮靠它区分） */
  inside?: string
}

interface WorkspaceInfo {
  id: string
  root: string
  name: string
}

async function clickButton(page: Page, match: Match): Promise<void> {
  await page.evaluate((m: Match) => {
    const root = m.inside === undefined ? document : document.querySelector(m.inside)
    if (root === null) throw new Error(`容器 ${String(m.inside)} 不在页面上`)
    const buttons = [...root.querySelectorAll<HTMLButtonElement>('button')]
    const visible = (b: HTMLButtonElement): boolean => b.getClientRects().length > 0
    const hit = buttons.find((b) => {
      if (!visible(b)) return false
      const text = (b.textContent ?? '').trim()
      const name = (b.getAttribute('aria-label') ?? text).trim()
      const title = b.getAttribute('title') ?? ''
      if (m.text !== undefined && text !== m.text) return false
      if (m.textIncludes !== undefined && !text.includes(m.textIncludes)) return false
      if (m.name !== undefined && name !== m.name) return false
      if (m.nameIncludes !== undefined && !name.includes(m.nameIncludes)) return false
      if (m.title !== undefined && title !== m.title) return false
      if (m.titleStartsWith !== undefined && !title.startsWith(m.titleStartsWith)) return false
      if (m.baseRoot !== undefined && b.dataset.baseRoot !== m.baseRoot) return false
      return true
    })
    if (hit === undefined) {
      const visibleList = buttons
        .filter(visible)
        .map((b) => `${(b.textContent ?? '').trim() || b.getAttribute('aria-label') || ''}|${b.title}`)
      throw new Error(`找不到按钮 ${JSON.stringify(m)}；画面上的按钮：${visibleList.slice(0, 40).join(' ; ')}`)
    }
    // 真人点按钮先聚焦；设置弹框关闭后焦点回到这里，靠它验证
    hit.focus()
    hit.click()
  }, match)
}

async function waitButton(page: Page, match: Match, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (m: Match) => {
      const root = m.inside === undefined ? document : document.querySelector(m.inside)
      if (root === null) return false
      const buttons = [...root.querySelectorAll<HTMLButtonElement>('button')]
      return buttons.some((b) => {
        if (b.getClientRects().length === 0) return false
        const text = (b.textContent ?? '').trim()
        const name = (b.getAttribute('aria-label') ?? text).trim()
        const title = b.getAttribute('title') ?? ''
        if (m.text !== undefined && text !== m.text) return false
        if (m.textIncludes !== undefined && !text.includes(m.textIncludes)) return false
        if (m.name !== undefined && name !== m.name) return false
        if (m.nameIncludes !== undefined && !name.includes(m.nameIncludes)) return false
        if (m.title !== undefined && title !== m.title) return false
        if (m.titleStartsWith !== undefined && !title.startsWith(m.titleStartsWith)) return false
        if (m.baseRoot !== undefined && b.dataset.baseRoot !== m.baseRoot) return false
        return true
      })
    },
    { timeout },
    match,
  )
}

async function waitText(page: Page, needle: string, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction((text: string) => document.body.innerText.includes(text), { timeout }, needle)
}

/** 树的行是 role="treeitem" 的 div（不再是 button）：按行名找并点 */
async function clickTreeRow(page: Page, selector: string, name: string): Promise<void> {
  await page.evaluate(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      const hit = rows.find(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
      if (hit === undefined) {
        const visible = rows
          .filter((row) => row.getClientRects().length > 0)
          .map((row) => (row.textContent ?? '').trim())
        throw new Error(`树 ${sel} 里找不到行 ${JSON.stringify(target)}；可见行：${visible.slice(0, 40).join(' ; ')}`)
      }
      hit.click()
    },
    selector,
    name,
  )
}

async function waitTreeRow(page: Page, selector: string, name: string, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      return rows.some(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
    },
    { timeout },
    selector,
    name,
  )
}

async function waitDialog(page: Page, present: boolean, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (want: boolean) => (document.querySelector('[data-slot="dialog-content"]') !== null) === want,
    { timeout },
    present,
  )
}

const KNOWLEDGE_SECTION = '[data-section="workspace-knowledge"]'
const FILE_TREE = '[data-section="file-tree"]'
/** 1×1 透明 PNG：能被 Chromium 解码的图片样本（图片查看器要 naturalWidth > 0） */
const LOGO_PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='

async function focusInside(page: Page, selector: string): Promise<boolean> {
  return page.evaluate((sel: string) => {
    const container = document.querySelector(sel)
    const active = document.activeElement
    return container !== null && active !== null && container.contains(active)
  }, selector)
}

async function replaceInput(page: Page, selector: string, value: string): Promise<void> {
  await page.focus(selector)
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyA')
  await page.keyboard.up('Control')
  await page.keyboard.press('Backspace')
  if (value !== '') await page.keyboard.type(value)
}

async function ensureRightSidebarOpen(page: Page): Promise<void> {
  await page.evaluate(() => {
    // 收起时内层内容还留着展开宽度，量外层 [data-sidebar="right"] 才准
    const panel = document.querySelector<HTMLElement>('[data-sidebar="right"]')
    if (panel !== null && panel.getBoundingClientRect().width >= 10) return
    document.querySelector<HTMLButtonElement>('button[title^="知识库"]')?.click()
  })
}

/** 页面里给 WebSocket 套一层记录器：重连用例要能主动把连接掐掉 */
function watchWebSockets(): void {
  const Native = window.WebSocket
  const sockets: WebSocket[] = []
  function Watched(url: string | URL, protocols?: string | string[]): WebSocket {
    const socket = new Native(url, protocols)
    // 只记连 daemon 的 /ws；Vite 的 HMR 连接（路径 /）不能掐，掐了客户端会整页重载
    const pathname = new URL(typeof url === 'string' ? url : url.toString(), location.href).pathname
    if (pathname === '/ws') sockets.push(socket)
    return socket
  }
  Watched.prototype = Native.prototype
  Object.assign(Watched, {
    CONNECTING: Native.CONNECTING,
    OPEN: Native.OPEN,
    CLOSING: Native.CLOSING,
    CLOSED: Native.CLOSED,
  })
  Object.defineProperty(window, 'WebSocket', { value: Watched, configurable: true, writable: true })
  Object.defineProperty(window, '__wemSockets', { value: sockets, configurable: true })
}

const t0 = performance.now()

await withWem(async (w) => {
  const space = path.join(w.dataDir, 'space')
  const workbench = w.workspaceDir
  const workbench2 = path.join(path.dirname(workbench), 'workbench2')
  await mkdir(space, { recursive: true })
  await mkdir(path.join(workbench, 'src', 'nested'), { recursive: true })
  await mkdir(path.join(workbench, 'WemNotes'), { recursive: true })
  await mkdir(path.join(workbench2, 'WemNotes'), { recursive: true })
  await writeFile(path.join(workbench, 'README.md'), '# 交互回归\n', 'utf8')
  await writeFile(path.join(workbench, 'src', 'a.ts'), 'export const a = 1\n', 'utf8')
  await writeFile(path.join(workbench, 'src', 'nested', 'b.ts'), 'export const b = 2\n', 'utf8')
  await writeFile(path.join(workbench, 'logo.png'), Buffer.from(LOGO_PNG, 'base64'))
  // 打不开的二进制：tiff 留在二进制名单里（浏览器解不了），点开只给一句说明、不开标签
  await writeFile(path.join(workbench, 'photo.tiff'), Buffer.from([0x49, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00]))

  const { workspace: globalBase } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', { path: space })
  await w.rpc('documents.create', { workspace: globalBase.id, title: '全局笔记' })

  const { workspace: notesBase } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', {
    path: path.join(workbench, 'WemNotes'),
  })
  await w.rpc('documents.create', { workspace: notesBase.id, title: '周会记录' })
  const { workspace: notes2Base } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', {
    path: path.join(workbench2, 'WemNotes'),
  })
  await w.rpc('documents.create', { workspace: notes2Base.id, title: '二号文档' })
  let hasFolder = true
  try {
    await mkdir(path.join(workbench, 'WemNotes', '归档'), { recursive: true })
    await w.rpc('documents.create', { workspace: notesBase.id, title: '归档计划', folder: '归档' })
  } catch (error) {
    hasFolder = false
    console.log(`[interactions] 带文件夹的文档没建出来（后面不检查归档分组）：${String(error)}`)
  }
  console.log(`[interactions] 数据：全局 ${globalBase.root}；WemNotes ${notesBase.root}（归档分组 ${hasFolder}）`)

  await w.page.evaluateOnNewDocument(watchWebSockets)
  await w.page.evaluate(
    (value) => localStorage.setItem('wem-folders', JSON.stringify({ state: value, version: 0 })),
    { personalDir: space, dir: workbench, recent: [workbench, workbench2] },
  )
  await reloadPage(w.page)

  // ─── 一、文件树：懒加载 / 展开折叠 / 重连刷新 / 二进制 / 打开代码文件 ───
  await clickButton(w.page, { title: '工作台' })
  await waitTreeRow(w.page, FILE_TREE, 'src')
  // 知识库文件夹（WemNotes）从文件树里隐掉；左侧工作台知识库区块把它列出来，默认展开显示文档
  await w.page.waitForFunction(
    ([sectionSel, treeSel, notesRoot]) => {
      const section = document.querySelector(sectionSel)
      const tree = document.querySelector(treeSel)
      if (section === null || tree === null) return false
      const hasBase = [...section.querySelectorAll<HTMLButtonElement>('button')].some(
        (b) => b.dataset.baseRoot === notesRoot && b.getAttribute('aria-expanded') === 'true',
      )
      const treeRows = [...tree.querySelectorAll<HTMLElement>('[role="treeitem"]')]
      const hidesNotes = !treeRows.some((row) => (row.textContent ?? '').trim() === 'WemNotes')
      const hasReadme = treeRows.some((row) => (row.textContent ?? '').trim() === 'README.md')
      return hasBase && hidesNotes && hasReadme
    },
    { timeout: WAIT_MS },
    [KNOWLEDGE_SECTION, FILE_TREE, notesBase.root],
  )
  await waitText(w.page, '周会记录')
  if (hasFolder) await waitText(w.page, '归档')
  console.log('[interactions] 左栏  知识库区块列出 WemNotes（默认展开）并在文件树里隐掉它')

  // 展开 / 折叠：折起来文档消失；切去「对话」再回来还是折着（模块级表记住）
  await clickButton(w.page, { baseRoot: notesBase.root, inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) =>
      ![...(document.querySelector(sel)?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])].some(
        (row) => (row.textContent ?? '').trim() === '周会记录',
      ),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await clickButton(w.page, { text: '对话', inside: '[data-sidebar="left"]' })
  await w.page.waitForFunction((sel) => document.querySelector(sel) === null, { timeout: WAIT_MS }, KNOWLEDGE_SECTION)
  await clickButton(w.page, { text: '文件', inside: '[data-sidebar="left"]' })
  await w.page.waitForFunction((sel) => document.querySelector(sel) !== null, { timeout: WAIT_MS }, KNOWLEDGE_SECTION)
  assert.equal(
    await w.page.evaluate(
      (sel) => [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].some(
        (b) => b.getAttribute('aria-expanded') === 'false',
      ),
      KNOWLEDGE_SECTION,
    ),
    true,
    '折起来的知识库入口切视图回来应仍是折起的',
  )
  await clickButton(w.page, { baseRoot: notesBase.root, inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) =>
      [...(document.querySelector(sel)?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])].some(
        (row) => (row.textContent ?? '').trim() === '周会记录',
      ),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  console.log('[interactions] 左栏  折叠状态跨视图保留；再展开文档回来')

  // 文件夹：新建（可多级）、在文件夹里新建文档、非空不能删并说明原因、空文件夹能删
  await clickButton(w.page, { name: '新建文件夹', inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="新建文件夹名"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[aria-label="新建文件夹名"]`, '资料/读书')
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} [data-folder-path="资料/读书"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  const openFolderMenu = async (folderPath: string): Promise<void> => {
    await w.page.evaluate(
      (sel, path) => {
        const target = document.querySelector<HTMLElement>(`${sel} [data-folder-path="${path}"]`)
        target?.dispatchEvent(
          new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2, clientX: 120, clientY: 120 }),
        )
      },
      KNOWLEDGE_SECTION,
      folderPath,
    )
    await w.page.waitForFunction(
      () => document.querySelector('[role="menuitem"]') !== null,
      { timeout: WAIT_MS },
    )
  }
  const clickMenuItem = async (text: string): Promise<void> => {
    await w.page.evaluate((label) => {
      const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
        (element) => (element.textContent ?? '').includes(label),
      )
      item?.click()
    }, text)
    // 菜单关完再往下走，免得下一次 openFolderMenu 看到上一条还没退场的菜单
    await w.page.waitForFunction(() => document.querySelector('[role="menuitem"]') === null, {
      timeout: WAIT_MS,
    })
  }
  await openFolderMenu('资料/读书')
  await clickMenuItem('新建文档')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="新建文档标题"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[aria-label="新建文档标题"]`, '无标题文档')
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, KNOWLEDGE_SECTION, '无标题文档')
  const createdInFolder = await w.rpc<{ documents: { doc_id: string; title: string; folder: string }[] }>(
    'documents.list',
    { workspace: notesBase.id },
  )
  const folderDoc = createdInFolder.documents.find((doc) => doc.title === '无标题文档')
  assert.equal(folderDoc?.folder, '资料/读书', '「在此新建文档」应把文档建在对应文件夹里')
  // 文件夹可折叠：折起来它里面的文档跟着藏起来，再展开又回来（折叠按知识库根记在模块级表里）
  await clickTreeRow(w.page, KNOWLEDGE_SECTION, '资料')
  await w.page.waitForFunction(
    (sel) => !(document.querySelector(sel)?.textContent ?? '').includes('无标题文档'),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  assert.equal(
    await w.page.evaluate(
      (sel) =>
        document.querySelector<HTMLElement>(`${sel} [data-folder-path="资料"]`)?.dataset['folderExpanded'] ?? null,
      KNOWLEDGE_SECTION,
    ),
    'false',
    '折起来的文件夹应标成折起',
  )
  console.log(
    `[interactions] 左栏  文档树文件夹可折起来（里面的文档一起收起）；截图 ${await w.shot('interactions-knowledge-fold')}`,
  )
  await clickTreeRow(w.page, KNOWLEDGE_SECTION, '资料')
  await w.page.waitForFunction(
    (sel) => (document.querySelector(sel)?.textContent ?? '').includes('无标题文档'),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await openFolderMenu('资料/读书')
  await clickMenuItem('删除')
  await waitText(w.page, '只能删空文件夹')
  await clickButton(w.page, { name: '新建文件夹', inside: KNOWLEDGE_SECTION })
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[aria-label="新建文件夹名"]`, '空夹')
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} [data-folder-path="空夹"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await openFolderMenu('空夹')
  await clickMenuItem('删除')
  await waitDialog(w.page, true)
  await clickButton(w.page, { text: '删除文件夹', inside: '[data-slot="dialog-content"]' })
  await waitDialog(w.page, false)
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} [data-folder-path="空夹"]`) === null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  const afterDelete = await w.rpc<{ folders: { path: string }[] }>('documents.list', {
    workspace: notesBase.id,
  })
  assert.equal(
    afterDelete.folders.some((folder) => folder.path === '空夹'),
    false,
    '空文件夹删除后不应再出现在清单里',
  )
  console.log('[interactions] 左栏  文档树文件夹：新建多级、在文件夹里新建文档、非空禁删、空文件夹可删')
  assert.equal(
    await w.page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].some(
        (row) => (row.textContent ?? '').trim() === 'a.ts' && row.getClientRects().length > 0,
      ),
    ),
    false,
    '没展开的 src 里不应该先出现子项（懒加载）',
  )
  await clickTreeRow(w.page, FILE_TREE, 'src')
  await waitTreeRow(w.page, FILE_TREE, 'a.ts')
  await clickTreeRow(w.page, FILE_TREE, 'nested')
  await waitTreeRow(w.page, FILE_TREE, 'b.ts')
  await clickTreeRow(w.page, FILE_TREE, 'src')
  await w.page.waitForFunction(
    () =>
      ![...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].some(
        (row) => (row.textContent ?? '').trim() === 'a.ts' && row.getClientRects().length > 0,
      ),
    { timeout: WAIT_MS },
  )
  await clickTreeRow(w.page, FILE_TREE, 'src')
  await waitTreeRow(w.page, FILE_TREE, 'a.ts')
  console.log('[interactions] 文件树  懒加载 / 展开折叠通过')

  // WS 重连后展开着的子目录跟着根刷新：新文件出现在 src 下
  await writeFile(path.join(workbench, 'src', 'reconnected.ts'), 'export const reconnected = true\n', 'utf8')
  await writeFile(path.join(workbench, '重新连上.txt'), 'root\n', 'utf8')
  const closed = await w.page.evaluate(() => {
    const sockets = (window as unknown as { __wemSockets?: WebSocket[] }).__wemSockets ?? []
    for (const socket of sockets) socket.close()
    return sockets.length
  })
  assert.ok(closed >= 1, '页面里应当至少有一条被记录的 WebSocket 连接')
  // 根的重新列出先出现（证明确实重连上了），再等展开着的 src 里的新文件（证明子目录也刷新）
  await waitTreeRow(w.page, FILE_TREE, '重新连上.txt', 20_000)
  await waitTreeRow(w.page, FILE_TREE, 'reconnected.ts', 20_000)
  console.log('[interactions] 文件树  WS 重连后展开着的 src 拉到新文件 reconnected.ts')

  await clickTreeRow(w.page, FILE_TREE, 'photo.tiff')
  await waitText(w.page, '二进制文件，暂不支持预览：photo.tiff')
  console.log('[interactions] 文件树  二进制只给一句说明，不开标签')

  // logo.png 是 Chromium 能解的图片：点开进图片查看器（字节走 daemon 的 /file?path=）
  await clickTreeRow(w.page, FILE_TREE, 'logo.png')
  await w.page.waitForFunction(
    () => {
      const img = document.querySelector<HTMLImageElement>('img[alt="logo.png"]')
      return img !== null && img.complete && img.naturalWidth > 0
    },
    { timeout: WAIT_MS },
  )
  assert.equal(
    await w.page.evaluate(() => document.querySelectorAll('img[alt="photo.tiff"]').length),
    0,
    '打不开的 tiff 不该进查看器',
  )
  console.log(`[interactions] 文件树  打开 logo.png 进图片查看器；截图 ${await w.shot('interactions-image-viewer')}`)

  // 打开 a.ts（Monaco 首次优化可能整页重载，重试几轮）
  let codeOpened = false
  for (let attempt = 1; attempt <= 3 && !codeOpened; attempt++) {
    await clickButton(w.page, { title: '工作台' })
    await waitTreeRow(w.page, FILE_TREE, 'src')
    const hasA = await w.page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].some(
        (row) => (row.textContent ?? '').trim() === 'a.ts' && row.getClientRects().length > 0,
      ),
    )
    if (!hasA) await clickTreeRow(w.page, FILE_TREE, 'src')
    await waitTreeRow(w.page, FILE_TREE, 'a.ts')
    await clickTreeRow(w.page, FILE_TREE, 'a.ts')
    codeOpened = await w.page
      .waitForFunction(() => document.querySelector('.monaco-editor .view-lines') !== null, { timeout: 30_000 })
      .then(() => true)
      .catch(() => false)
    if (!codeOpened) {
      console.log(`[interactions] 代码文件第 ${attempt} 次没开成（vite 重载？），重来`)
      await w.page.waitForFunction(() => (document.getElementById('root')?.childElementCount ?? 0) > 0, { timeout: WAIT_MS })
    }
  }
  assert.equal(codeOpened, true, 'Monaco 编辑器 30 秒内没画出来')
  console.log('[interactions] 文件树  打开 a.ts 进 Monaco')
  console.log(`[interactions] 截图  ${await w.shot('interactions-filetree')}`)

  // ─── 1.5 文件树头部图标钮（终端 / 全部折叠）与面包屑 ───
  // 根里再放 16 个文件，把 src/nested 推到可视区之外：后面验证「点面包屑 → 展开并滚到」
  for (let i = 1; i <= 16; i++) {
    await writeFile(path.join(workbench, `fill-${String(i).padStart(2, '0')}.txt`), 'x\n', 'utf8')
  }
  await w.page.evaluate(() => {
    const sockets = (window as unknown as { __wemSockets?: WebSocket[] }).__wemSockets ?? []
    for (const socket of sockets) socket.close()
  })
  await waitTreeRow(w.page, FILE_TREE, 'fill-16.txt')
  const iconBox = await w.page.evaluate(() => {
    const box = (selector: string): { button: number[]; icon: number[] } | null => {
      const button = document.querySelector<HTMLElement>(selector)
      const svg = button?.querySelector('svg')
      if (button === null || button === undefined || svg === null || svg === undefined) return null
      const b = button.getBoundingClientRect()
      const s = svg.getBoundingClientRect()
      return { button: [Math.round(b.width), Math.round(b.height)], icon: [Math.round(s.width), Math.round(s.height)] }
    }
    return {
      tree: box('[data-section="file-tree"] button[aria-label="全部折叠"]'),
      knowledge: box('[data-section="workspace-knowledge"] button[aria-label="新建文档"]'),
    }
  })
  assert.deepEqual(iconBox.tree, { button: [20, 20], icon: [16, 16] }, '文件树头图标钮应为 20×20、16px 图标')
  assert.deepEqual(iconBox.knowledge, { button: [20, 20], icon: [16, 16] }, '知识库树头图标钮应为 20×20、16px 图标')
  const isTreeDirOpen = (absolute: string): Promise<boolean> =>
    w.page.evaluate(
      (sel: string, target: string) => {
        const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [data-tree-path]`)]
        const row = rows.find(
          (candidate) =>
            (candidate.getAttribute('data-tree-path') ?? '').replace(/\\/g, '/').toLowerCase() ===
            target.replace(/\\/g, '/').toLowerCase(),
        )
        return row !== undefined && row.getAttribute('data-tree-expanded') === 'true'
      },
      FILE_TREE,
      absolute,
    )
  const srcPath = path.join(workbench, 'src')
  const nestedPath = path.join(srcPath, 'nested')
  if (!(await isTreeDirOpen(srcPath))) await clickTreeRow(w.page, FILE_TREE, 'src')
  await waitTreeRow(w.page, FILE_TREE, 'nested')
  if (!(await isTreeDirOpen(nestedPath))) await clickTreeRow(w.page, FILE_TREE, 'nested')
  await waitTreeRow(w.page, FILE_TREE, 'b.ts')
  await clickTreeRow(w.page, FILE_TREE, 'b.ts')
  await w.page.waitForFunction(() => document.querySelector('.monaco-editor .view-lines') !== null, { timeout: 30_000 })
  await w.page.waitForFunction(
    () => {
      const crumb = document.querySelector('[data-slot="breadcrumb"]')
      return crumb !== null && (crumb.textContent ?? '').includes('b.ts')
    },
    { timeout: WAIT_MS },
  )
  const breadcrumb = await w.page.evaluate(() => {
    const nav = document.querySelector('[data-slot="breadcrumb"]')
    return {
      buttons: [...(nav?.querySelectorAll('button') ?? [])].map((b) => (b.textContent ?? '').trim()),
      current: (nav?.querySelector('[aria-current="page"]')?.textContent ?? '').trim(),
    }
  })
  assert.deepEqual(
    breadcrumb.buttons,
    [path.basename(workbench), 'src', 'nested'],
    `面包屑应从工作台名起、每段文件夹可点：${JSON.stringify(breadcrumb)}`,
  )
  assert.equal(breadcrumb.current, 'b.ts', `最后一段应是当前文件且不可点：${JSON.stringify(breadcrumb)}`)

  // 全部折叠 → 树只剩根；点面包屑中间的 nested → src 与 nested 重新展开并滚进视野
  await clickButton(w.page, { name: '全部折叠', inside: FILE_TREE })
  await w.page.waitForFunction(
    (sel) =>
      ![...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)].some(
        (row) => (row.textContent ?? '').trim() === 'b.ts' && row.getClientRects().length > 0,
      ),
    { timeout: WAIT_MS },
    FILE_TREE,
  )
  await w.page.evaluate((sel) => {
    const scroller = document.querySelector<HTMLElement>(`${sel} .overflow-y-auto`)
    if (scroller !== null) scroller.scrollTop = scroller.scrollHeight
  }, FILE_TREE)
  await clickButton(w.page, { text: 'nested', inside: '[data-slot="breadcrumb"]' })
  await w.page.waitForFunction(
    ([sel, target]) => {
      const tree = document.querySelector<HTMLElement>(sel)
      const scroller = tree?.querySelector<HTMLElement>('.overflow-y-auto')
      if (tree === null || tree === undefined || scroller === null || scroller === undefined) return false
      const rows = [...tree.querySelectorAll<HTMLElement>('[data-tree-path]')]
      const row = rows.find(
        (candidate) =>
          (candidate.getAttribute('data-tree-path') ?? '').replace(/\\/g, '/').toLowerCase() ===
          target.replace(/\\/g, '/').toLowerCase(),
      )
      if (row === undefined) return false
      const box = scroller.getBoundingClientRect()
      const rect = row.getBoundingClientRect()
      return rect.bottom > box.top && rect.top < box.bottom
    },
    { timeout: 10_000 },
    [FILE_TREE, nestedPath],
  )
  await waitTreeRow(w.page, FILE_TREE, 'b.ts')
  console.log(`[interactions] 文件树  图标钮终端 / 全部折叠；面包屑含工作台名，点 nested 展开并滚到  ${await w.shot('interactions-breadcrumb')}`)

  // 窄宽度：从中间折，保留工作台名与文件名；「…」菜单列出被折的段，点它展开并滚到
  await w.page.setViewport({ width: 500, height: 900 })
  await w.page.waitForFunction(
    () => document.querySelector('[data-slot="breadcrumb"] button[aria-haspopup="menu"]') !== null,
    { timeout: WAIT_MS },
  )
  const foldedLabel = await w.page.evaluate(
    () => document.querySelector('[data-slot="breadcrumb"] button[aria-haspopup="menu"]')?.getAttribute('aria-label') ?? '',
  )
  assert.ok(foldedLabel.startsWith('被折叠的文件夹'), `窄宽度应出现「…」折叠菜单，实际 aria-label=${foldedLabel}`)
  await w.shot('interactions-breadcrumb-narrow')
  await clickButton(w.page, { nameIncludes: '被折叠的文件夹', inside: '[data-slot="breadcrumb"]' })
  await w.page.waitForFunction(() => document.querySelector('[role="menu"][aria-label="被折叠的文件夹"]') !== null, {
    timeout: WAIT_MS,
  })
  const folded = await w.page.evaluate(() =>
    [...document.querySelectorAll<HTMLButtonElement>('[role="menu"][aria-label="被折叠的文件夹"] [role="menuitem"]')].map(
      (b) => (b.textContent ?? '').trim(),
    ),
  )
  assert.ok(folded.length >= 1 && folded.includes('src'), `折叠菜单应列出被折的文件夹段：${JSON.stringify(folded)}`)
  await w.page.evaluate(() => {
    const item = [
      ...document.querySelectorAll<HTMLButtonElement>('[role="menu"][aria-label="被折叠的文件夹"] [role="menuitem"]'),
    ].find((b) => (b.textContent ?? '').trim() === 'src')
    if (item === undefined) throw new Error('折叠菜单里没有 src')
    item.click()
  })
  await w.page.waitForFunction(() => document.querySelector('[role="menu"][aria-label="被折叠的文件夹"]') === null, {
    timeout: WAIT_MS,
  })
  await w.page.waitForFunction(
    ([sel, target]) => {
      const tree = document.querySelector<HTMLElement>(sel)
      if (tree === null) return false
      const row = [...tree.querySelectorAll<HTMLElement>('[data-tree-path]')].find(
        (candidate) =>
          (candidate.getAttribute('data-tree-path') ?? '').replace(/\\/g, '/').toLowerCase() ===
          target.replace(/\\/g, '/').toLowerCase(),
      )
      return row !== undefined && row.getBoundingClientRect().height > 0
    },
    { timeout: 8000 },
    [FILE_TREE, srcPath],
  )
  await w.page.setViewport({ width: 1440, height: 900 })
  await sleep(150)

  // ─── 二、右侧知识库面板：只有全局知识库；左侧区块里初始化弹框 ───
  await ensureRightSidebarOpen(w.page)
  await w.page.waitForFunction(
    (rightSel) => {
      const right = document.querySelector(rightSel)
      if (right === null) return false
      const text = right.textContent ?? ''
      return text.includes('全局笔记') && !text.includes('周会记录') && !text.includes('WemNotes')
    },
    { timeout: WAIT_MS },
    '[data-sidebar="right"]',
  )
  const rightTitle = await w.page.evaluate(
    () => document.querySelector('[data-sidebar="right"] span')?.textContent?.trim() ?? null,
  )
  assert.equal(
    rightTitle,
    globalBase.name,
    `右侧面板标题应是全局知识库自己的名字（${globalBase.name}），实际：${rightTitle}`,
  )
  assert.equal(
    await w.page.evaluate(() => document.querySelector('[data-slot="knowledge-switcher-trigger"]') === null),
    true,
    '右侧面板不再有知识库切换列表',
  )
  console.log(`[interactions] 右栏  只列全局知识库（全局笔记），不含工作台里的 WemNotes / 周会记录；截图 ${await w.shot('interactions-knowledge')}`)

  // 左侧区块的初始化弹框：焦点在框内 / 空名字有错 / Esc 关闭
  await clickButton(w.page, { nameIncludes: '下初始化知识库', inside: KNOWLEDGE_SECTION })
  await waitDialog(w.page, true)
  const initFocus = await focusInside(w.page, '[data-slot="dialog-content"]')
  assert.equal(initFocus, true, '初始化弹框打开时焦点应在弹框内')
  await replaceInput(w.page, '#new-knowledge-folder', '')
  await clickButton(w.page, { text: '初始化', inside: '[data-slot="dialog-content"]' })
  await waitText(w.page, '名字不能为空')
  await w.page.keyboard.press('Escape')
  await waitDialog(w.page, false)
  const initOpener = await w.page.evaluate(() => document.activeElement?.getAttribute('title') ?? '')
  assert.ok(
    initOpener.includes('初始化知识库'),
    `初始化弹框 Esc 关闭后焦点应回到触发按钮，实际 title=${initOpener}`,
  )
  console.log('[interactions] 左栏  初始化弹框：焦点在框内、空名字报「名字不能为空」、Esc 关闭')

  // ─── 三、设置：分类切换不丢草稿 / 校验 / 外观 / 个人空间 / Esc 焦点 ───
  // 弹框里的按钮一律在弹框里找：后面开着的代码文件标签自己也有一个「保存」，全局按文字找会点到它
  const DIALOG = '[data-slot="dialog-content"]'
  await clickButton(w.page, { title: '设置' })
  await waitDialog(w.page, true)
  assert.equal(await focusInside(w.page, '[data-slot="dialog-content"]'), true, '设置对话框打开时焦点应在框内')

  await clickButton(w.page, { text: 'Agent', inside: DIALOG })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-content"]')
      return dialog !== null && !dialog.innerText.includes('读取配置中') && dialog.innerText.includes('保存')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加服务商', inside: DIALOG })
  await waitText(w.page, '有未保存的修改')
  const settingsOverflow = await w.page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-content"]')
    if (dialog === null) return [{ tag: 'dialog', cls: 'missing', scrollWidth: 0, clientWidth: 0 }]
    const bad: { tag: string; cls: string; scrollWidth: number; clientWidth: number }[] = []
    for (const el of [dialog, ...dialog.querySelectorAll('*')]) {
      if (!(el instanceof HTMLElement)) continue
      if (el.getClientRects().length === 0) continue
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName)) continue
      const style = getComputedStyle(el)
      if (!/(auto|scroll)/.test(style.overflowX)) continue
      if (el.scrollWidth > el.clientWidth + 1) {
        bad.push({ tag: el.tagName, cls: el.className, scrollWidth: el.scrollWidth, clientWidth: el.clientWidth })
      }
    }
    return bad
  })
  assert.deepEqual(settingsOverflow, [], '设置面板内容不应横向溢出')
  const protocolShown = await w.page.evaluate(() => {
    const dialog = document.querySelector('[data-slot="dialog-content"]')
    return dialog !== null && (dialog as HTMLElement).innerText.includes('Chat（OpenAI 兼容')
  })
  assert.equal(protocolShown, true, '新服务商的协议下拉应显示当前选项的文案，而不是空白')
  await clickButton(w.page, { text: '保存', inside: DIALOG })
  await waitText(w.page, '先选一个默认模型')
  await w.shot('interactions-settings-agent')
  console.log('[interactions] 设置  Agent：加空服务商后有未保存标记；保存前校验报「先选一个默认模型」')

  // 切去 MCP 再回来：模型面板的草稿还在
  await clickButton(w.page, { text: 'MCP', inside: DIALOG })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector('[data-slot="dialog-content"]')
      return dialog !== null && !(dialog as HTMLElement).innerText.includes('读取配置中')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加 MCP server', inside: DIALOG })
  await clickButton(w.page, { text: '保存', inside: DIALOG })
  await waitText(w.page, '第 1 个 server 还没有名字')
  await w.shot('interactions-settings-mcp')
  await clickButton(w.page, { text: '语音', inside: DIALOG })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector('[data-slot="dialog-content"]')
      return dialog !== null && !(dialog as HTMLElement).innerText.includes('读取配置中')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加 API 服务', inside: DIALOG })
  await clickButton(w.page, { text: '保存', inside: DIALOG })
  await waitText(w.page, '每个语音服务的 ID 不能为空')
  await w.shot('interactions-settings-audio')
  console.log('[interactions] 设置  MCP / 语音：空行保存前校验各有明确文案')

  await clickButton(w.page, { text: '外观', inside: DIALOG })
  await waitText(w.page, '跟随系统')
  await clickButton(w.page, { text: '深色', inside: DIALOG })
  assert.equal(
    await w.page.evaluate(() => document.documentElement.dataset['mode'] === 'dark'),
    true,
    '点「深色」应切到深色主题',
  )
  await clickButton(w.page, { text: '跟随系统', inside: DIALOG })

  await clickButton(w.page, { text: '个人空间', inside: DIALOG })
  await replaceInput(w.page, '#personal-dir', 'relative/path')
  await waitText(w.page, '要写绝对路径')
  const saveDisabled = await w.page.evaluate(() => {
    const dialog = document.querySelector('[data-slot="dialog-content"]')
    const buttons = [...(dialog?.querySelectorAll<HTMLButtonElement>('button') ?? [])]
    const save = buttons.find((b) => (b.textContent ?? '').trim() === '保存' && b.getClientRects().length > 0)
    return save?.disabled ?? null
  })
  assert.equal(saveDisabled, true, '相对路径时保存按钮应禁用')
  await w.shot('interactions-settings-space')

  // 回到 Agent：草稿还在
  await clickButton(w.page, { text: 'Agent', inside: DIALOG })
  const draftKept = await w.page.evaluate(() => {
    const dialog = document.querySelector('[data-slot="dialog-content"]')
    return (
      dialog !== null &&
      dialog.querySelector('input[placeholder="deepseek"]') !== null &&
      (dialog as HTMLElement).innerText.includes('有未保存的修改')
    )
  })
  assert.equal(draftKept, true, '切分类再回来，Agent 面板里新加的服务商与未保存标记应还在')
  await w.page.keyboard.press('Escape')
  await waitDialog(w.page, false)
  const settledTitle = await w.page.evaluate(() => document.activeElement?.getAttribute('title') ?? '')
  assert.equal(settledTitle, '设置', '设置弹框 Esc 关闭后焦点应回到打开它的设置按钮')
  console.log('[interactions] 设置  切分类草稿保留；Esc 关闭后焦点回到设置按钮')

  // ─── 四、命令面板 ───
  await w.page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  })
  await w.page.keyboard.down('Control')
  await w.page.keyboard.press('KeyK')
  await w.page.keyboard.up('Control')
  await w.page.waitForFunction(() => document.querySelector('[aria-label="命令面板"]') !== null, { timeout: WAIT_MS })
  await w.page.waitForFunction(
    () => document.activeElement?.getAttribute('aria-label') === '命令或文档',
    { timeout: WAIT_MS },
  )
  for (let i = 0; i < 12; i++) await w.page.keyboard.press('Tab')
  assert.equal(await focusInside(w.page, '[aria-label="命令面板"]'), true, 'Tab 循环后焦点仍应在命令面板内')

  await w.page.keyboard.type('不存在的命令')
  await waitText(w.page, '无匹配')
  await w.page.keyboard.press('ArrowDown')
  await w.page.keyboard.press('ArrowUp')
  await w.page.keyboard.press('Enter')
  assert.equal(
    await w.page.evaluate(() => document.querySelector('[aria-label="命令面板"]') !== null),
    true,
    '无匹配时回车不应关面板',
  )
  await replaceInput(w.page, '[aria-label="命令或文档"]', '')
  await waitText(w.page, '新建文档')
  await w.shot('interactions-palette')
  await w.page.keyboard.press('Escape')
  await w.page.waitForFunction(
    () => document.querySelector('[aria-label="命令面板"]') === null,
    { timeout: WAIT_MS },
  )
  const paletteOpener = await w.page.evaluate(() => document.activeElement?.getAttribute('title') ?? '')
  assert.equal(paletteOpener, '设置', '命令面板 Esc 关闭后焦点应回到打开前的控件')
  console.log('[interactions] 命令面板：打开焦点在搜索框、Tab 不跑出、无匹配回车不乱跑、Esc 关闭')

  // 上下键 + 回车执行「对话」
  await w.page.keyboard.down('Control')
  await w.page.keyboard.press('KeyK')
  await w.page.keyboard.up('Control')
  await w.page.waitForFunction(() => document.querySelector('[aria-label="命令面板"]') !== null, { timeout: WAIT_MS })
  await w.page.waitForFunction(
    () => document.activeElement?.getAttribute('aria-label') === '命令或文档',
    { timeout: WAIT_MS },
  )
  await w.page.keyboard.press('ArrowDown')
  const firstActive = await w.page.evaluate(
    () => document.querySelector('[aria-label="命令面板"] button[data-active="true"]')?.textContent?.trim() ?? '',
  )
  assert.ok(firstActive.startsWith('助手（全局对话）'), `下移一格的高亮应是「助手（全局对话）」，实际 ${firstActive}`)
  await w.page.keyboard.press('ArrowDown')
  const secondActive = await w.page.evaluate(
    () => document.querySelector('[aria-label="命令面板"] button[data-active="true"]')?.textContent?.trim() ?? '',
  )
  assert.ok(secondActive.startsWith('对话'), `再下移一格应是「对话」，实际 ${secondActive}`)
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    () => document.querySelector('[aria-label="命令面板"]') === null,
    { timeout: WAIT_MS },
  )
  await w.page.waitForFunction(() => document.querySelector('textarea') !== null, { timeout: WAIT_MS })
  console.log('[interactions] 命令面板：上下键换高亮，回车执行「对话」并关闭面板、开出对话标签')

  // 焦点不在面板里时 Esc 也能关
  await w.page.keyboard.down('Control')
  await w.page.keyboard.press('KeyK')
  await w.page.keyboard.up('Control')
  await w.page.waitForFunction(() => document.querySelector('[aria-label="命令面板"]') !== null, { timeout: WAIT_MS })
  await w.page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  })
  await w.page.keyboard.press('Escape')
  await w.page.waitForFunction(
    () => document.querySelector('[aria-label="命令面板"]') === null,
    { timeout: WAIT_MS },
  )
  console.log('[interactions] 命令面板：焦点被 blur 后 Esc 仍能关掉')

  // ─── 五、切换工作台：旧库关掉、新区块只列新库；活动旧标签按根懒重开 ───
  await clickTreeRow(w.page, KNOWLEDGE_SECTION, '周会记录')
  await w.page.waitForFunction(
    () => {
      const active = document.querySelector('[role="tab"][aria-selected="true"]')
      return (active?.textContent ?? '').includes('周会记录')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { text: path.basename(workbench), inside: '[data-sidebar="left"]' })
  await waitButton(w.page, { text: path.basename(workbench2) })
  await clickButton(w.page, { text: path.basename(workbench2) })
  await w.page.waitForFunction(
    ([sel, oldRoot, newRoot, newDoc]) => {
      const section = document.querySelector(sel)
      if (section === null) return false
      const roots = [...section.querySelectorAll<HTMLButtonElement>('button')].map((b) => b.dataset.baseRoot)
      return (
        roots.includes(newRoot) &&
        !roots.includes(oldRoot) &&
        (section.textContent ?? '').includes(newDoc)
      )
    },
    { timeout: WAIT_MS },
    [KNOWLEDGE_SECTION, notesBase.root, notes2Base.root, '二号文档'],
  )
  let reopened: { id: string; root: string }[] = []
  for (let attempt = 0; attempt < 60; attempt++) {
    const listed = await w.rpc<{ workspaces: { id: string; root: string }[] }>('workspaces.list', {})
    reopened = listed.workspaces
    if (
      reopened.some((item) => item.root === notesBase.root) &&
      reopened.some((item) => item.root === notes2Base.root)
    ) {
      break
    }
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  const oldHandle = reopened.find((item) => item.root === notesBase.root)
  assert.ok(oldHandle !== undefined, '活动标签指向的旧库应按根 workspaces.open 懒重开')
  const oldDocs = await w.rpc<{ documents: { title: string }[] }>('documents.list', {
    workspace: oldHandle.id,
  })
  assert.equal(
    oldDocs.documents.some((doc) => doc.title === '周会记录'),
    true,
    '重开的旧库仍能读到原来的文档',
  )
  assert.equal(
    await w.page.evaluate(
      ([sel, oldRoot]) =>
        [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].some(
          (b) => b.dataset.baseRoot === oldRoot,
        ),
      [KNOWLEDGE_SECTION, notesBase.root],
    ),
    false,
    '旧工作台的知识库不该回到新区块的列表里',
  )
  assert.equal(
    await w.page.evaluate(() => document.body.innerText.includes('知识库打不开')),
    false,
    '按根懒重开成功时不该显示「知识库打不开」',
  )
  console.log(`[interactions] 切换工作台：旧库 close、新区块只列新库、活动旧标签按根懒重开；截图 ${await w.shot('interactions-workspace-switch')}`)

  // ─── 六、侧边栏右缘：整条高度可拖、悬停/拖动出引导线、双击复位、刷新后宽度保持 ───
  const sidebarWidth = (): Promise<number> =>
    w.page.evaluate(() => document.querySelector('[data-sidebar="left"]')?.getBoundingClientRect().width ?? 0)
  const handleInfo = (): Promise<
    { x: number; width: number; top: number; bottom: number; height: number; paneTop: number; paneBottom: number } | null
  > =>
    w.page.evaluate(() => {
      const el = document.querySelector<HTMLElement>('[data-resize-handle="sidebar"]')
      const pane = document.querySelector<HTMLElement>('[data-sidebar="left"]')
      if (el === null || pane === null) return null
      const rect = el.getBoundingClientRect()
      const paneRect = pane.getBoundingClientRect()
      return {
        x: rect.x + rect.width / 2,
        width: rect.width,
        top: rect.top,
        bottom: rect.bottom,
        height: rect.height,
        paneTop: paneRect.top,
        paneBottom: paneRect.bottom,
      }
    })
  const guideOpacity = (): Promise<string> =>
    w.page.evaluate(() => {
      const dot = document.querySelector<HTMLElement>('[data-resize-handle="sidebar"] span')
      return dot === null ? '' : getComputedStyle(dot).opacity
    })
  const firstHandle = await handleInfo()
  assert.ok(firstHandle !== null, '侧边栏右缘要有拖动柄')
  assert.ok(firstHandle.width >= 6 && firstHandle.width <= 8, `拖柄宽应在 6–8px，实际 ${firstHandle.width}`)
  assert.ok(
    Math.abs(firstHandle.top - firstHandle.paneTop) <= 1 && Math.abs(firstHandle.bottom - firstHandle.paneBottom) <= 1,
    `拖柄应覆盖侧边栏整条高度：${JSON.stringify(firstHandle)}`,
  )
  await w.page.mouse.move(firstHandle.x, firstHandle.top + 20)
  await sleep(160)
  assert.equal(await guideOpacity(), '1', '悬停拖柄应亮起 2px 引导线')
  await w.page.mouse.move(10, 500)
  await sleep(160)
  assert.equal(await guideOpacity(), '0', '鼠标离开后引导线应隐去')

  // 顶部 / 中部 / 底部三个 y 都能起拖：每次加 24px
  for (const fraction of [0.03, 0.5, 0.97]) {
    const info = await handleInfo()
    if (info === null) throw new Error('拖柄不见了')
    const before = await sidebarWidth()
    const y = info.top + info.height * fraction
    await w.page.mouse.move(info.x, y)
    await sleep(140)
    await w.page.mouse.down()
    await w.page.mouse.move(info.x + 24, y, { steps: 3 })
    await sleep(60)
    const during = await sidebarWidth()
    assert.equal(await guideOpacity(), '1', `拖动中引导线应常亮（y=${Math.round(y)}）`)
    await w.page.mouse.up()
    await sleep(150)
    const after = await sidebarWidth()
    assert.ok(after >= before + 20, `y=${Math.round(y)} 起拖应改宽：${before} → ${after}`)
    assert.ok(Math.abs(during - after) <= 2, `拖动中宽度应跟手：${during} → ${after}`)
  }
  const widened = await sidebarWidth()

  // 双击拖柄恢复默认宽度 260
  const forReset = await handleInfo()
  if (forReset === null) throw new Error('拖柄不见了')
  await w.page.mouse.click(forReset.x, forReset.top + forReset.height / 2, { count: 2 })
  await sleep(220)
  assert.equal(Math.round(await sidebarWidth()), 260, `双击拖柄应恢复默认宽度 260，实际 ${await sidebarWidth()}`)
  console.log(`[interactions] 侧栏  整高拖柄（${firstHandle.width}px）：顶/中/底都能拖，${widened.toFixed(0)}px 后双击复位 260`)

  // 持久化：装一条模拟 preload 桥（布局读写落 localStorage），拖宽后等去抖写盘，刷新应保持
  await w.page.evaluateOnNewDocument((port: number) => {
    const key = 'wem-e2e-layout'
    const ready = { kind: 'ready', version: 'e2e', owned: false, port }
    const off = (): (() => void) => () => {}
    const bridge = {
      daemon: {
        status: () => Promise.resolve(ready),
        ensure: () => Promise.resolve(ready),
        restart: () => Promise.resolve(ready),
        onStatus: off,
      },
      window: {
        minimize: () => Promise.resolve(),
        toggleMaximize: () => Promise.resolve(),
        close: () => Promise.resolve(),
        state: () => Promise.resolve({ maximized: false, fullScreen: false, systemControlsInset: 0 }),
        onState: off,
        onTrayToggle: off,
      },
      menu: { popup: () => Promise.resolve(), onAction: off },
      dialog: { openPath: () => Promise.resolve(null) },
      app: { platform: 'win32', homeDir: '/tmp/e2e-home', ensureDir: () => Promise.resolve() },
      layout: {
        read: () => Promise.resolve(localStorage.getItem(key)),
        write: (json: string) => {
          localStorage.setItem(key, json)
          return Promise.resolve()
        },
      },
      theme: {
        read: () => Promise.resolve({ id: 'wem', mode: 'system' }),
        write: () => Promise.resolve(),
        bootstrap: () => ({ id: 'wem', mode: 'system' }),
      },
    }
    ;(window as unknown as { wem?: unknown }).wem = bridge
  }, w.daemonPort)
  await w.page.reload({ waitUntil: 'load' })
  await w.page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await sleep(900)
  assert.equal(Math.round(await sidebarWidth()), 260, '带桥冷启动应按默认布局 260 开')
  const bridgeHandle = await handleInfo()
  if (bridgeHandle === null) throw new Error('带桥时找不到侧栏拖柄')
  await w.page.mouse.move(bridgeHandle.x, bridgeHandle.top + bridgeHandle.height / 2)
  await w.page.mouse.down()
  await w.page.mouse.move(bridgeHandle.x + 30, bridgeHandle.top + bridgeHandle.height / 2, { steps: 3 })
  await w.page.mouse.up()
  await sleep(700)
  const stored = await w.page.evaluate(() => localStorage.getItem('wem-e2e-layout'))
  assert.ok(stored !== null && stored.includes('"sidebar"'), `拖宽后应把布局写进桥：${String(stored).slice(0, 80)}`)
  await w.page.reload({ waitUntil: 'load' })
  await w.page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await w.page.waitForFunction(
    (expected: number) => {
      const width = document.querySelector('[data-sidebar="left"]')?.getBoundingClientRect().width ?? 0
      return Math.abs(width - expected) <= 2
    },
    { timeout: 5000 },
    290,
  )
  console.log(`[interactions] 侧栏  刷新后宽度保持 ${Math.round(await sidebarWidth())}px`)
})

console.log(`\n交互回归通过，总用时 ${Math.round(performance.now() - t0)} ms`)
