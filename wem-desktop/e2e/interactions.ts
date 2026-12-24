/**
 * 交互回归场景：node e2e/interactions.ts
 *
 * 覆盖这次打磨的交互面：
 * 1. 文件树：懒加载（没展开的目录不拉）、展开/折叠、WS 重连后展开着的子目录跟着刷新（新文件出现）、二进制置灰只给说明；
 * 2. 左栏工作台知识库区块：列出工作台里的库、文件树隐掉库根、折叠状态跨视图保留、文档树文件夹（新建多级 / 在文件夹里新建文档 /
 *    非空禁删说明原因 / 删空文件夹）；右侧只管全局知识库；初始化弹框（焦点在框内、空名字报错、Esc 关闭并归还焦点）；
 * 3. 单文件文档的「收录到知识库…」弹框（目标默认全局、可在弹框里新建文件夹）；
 * 4. 设置：分类切换不丢草稿、保存前校验报错可见、面板内容没有横向溢出、语音 / 个人空间校验提示、外观主题切换、
 *    Esc 关闭并把焦点还回设置按钮；
 * 5. 命令面板：打开后焦点在输入框、Tab 不跑出面板、上下键换高亮、无匹配时回车不乱跑、Esc 关闭（含焦点不在面板里）并归还焦点、
 *    回车执行「对话」命令并关闭面板；
 * 6. 切换工作台：旧工作台的知识库关掉、新区块只列新库、活动旧标签按根懒重开。
 *
 * 纯浏览器跑（不经 Electron）：打开文件夹 / 初始化到磁盘这类只经 preload 的动作（个人空间浏览、真的建目录）不点。
 */
import assert from 'node:assert/strict'
import { copyFile, mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

interface Match {
  text?: string
  textIncludes?: string
  title?: string
  titleStartsWith?: string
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
      const title = b.getAttribute('title') ?? ''
      if (m.text !== undefined && text !== m.text) return false
      if (m.textIncludes !== undefined && !text.includes(m.textIncludes)) return false
      if (m.title !== undefined && title !== m.title) return false
      if (m.titleStartsWith !== undefined && !title.startsWith(m.titleStartsWith)) return false
      return true
    })
    if (hit === undefined) {
      const visibleList = buttons.filter(visible).map((b) => `${(b.textContent ?? '').trim()}|${b.title}`)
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
        const title = b.getAttribute('title') ?? ''
        if (m.text !== undefined && text !== m.text) return false
        if (m.textIncludes !== undefined && !text.includes(m.textIncludes)) return false
        if (m.title !== undefined && title !== m.title) return false
        if (m.titleStartsWith !== undefined && !title.startsWith(m.titleStartsWith)) return false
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

async function waitDialog(page: Page, present: boolean, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (want: boolean) => (document.querySelector('[data-slot="dialog-content"]') !== null) === want,
    { timeout },
    present,
  )
}

const KNOWLEDGE_SECTION = '[data-section="workspace-knowledge"]'
const FILE_TREE = '[data-section="file-tree"]'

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
  await writeFile(path.join(workbench, 'logo.png'), Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))

  const { workspace: globalBase } = await w.rpc<{ workspace: WorkspaceInfo }>('workspaces.init', { path: space })
  await w.rpc('documents.create', { workspace: globalBase.id, title: '全局笔记' })
  await copyFile(path.join(space, '全局笔记.wemd'), path.join(workbench, '单篇.wemd'))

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
  await waitButton(w.page, { text: 'src' })
  // 知识库文件夹（WemNotes）从文件树里隐掉；左侧工作台知识库区块把它列出来，默认展开显示文档
  await w.page.waitForFunction(
    ([sectionSel, treeSel, notesRoot]) => {
      const section = document.querySelector(sectionSel)
      const tree = document.querySelector(treeSel)
      if (section === null || tree === null) return false
      const hasBase = [...section.querySelectorAll<HTMLButtonElement>('button')].some(
        (b) => b.title === notesRoot && b.getAttribute('aria-expanded') === 'true',
      )
      const treeButtons = [...tree.querySelectorAll<HTMLButtonElement>('button')]
      const hidesNotes = !treeButtons.some((b) => (b.textContent ?? '').trim() === 'WemNotes')
      const hasReadme = treeButtons.some((b) => (b.textContent ?? '').trim() === 'README.md')
      return hasBase && hidesNotes && hasReadme
    },
    { timeout: WAIT_MS },
    [KNOWLEDGE_SECTION, FILE_TREE, notesBase.root],
  )
  await waitText(w.page, '周会记录')
  if (hasFolder) await waitText(w.page, '归档')
  console.log('[interactions] 左栏  知识库区块列出 WemNotes（默认展开）并在文件树里隐掉它')

  // 展开 / 折叠：折起来文档消失；切去「对话」再回来还是折着（模块级表记住）
  await clickButton(w.page, { title: notesBase.root, inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) =>
      ![...(document.querySelector(sel)?.querySelectorAll<HTMLButtonElement>('button') ?? [])].some(
        (b) => (b.textContent ?? '').trim() === '周会记录',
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
  await clickButton(w.page, { title: notesBase.root, inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) =>
      [...(document.querySelector(sel)?.querySelectorAll<HTMLButtonElement>('button') ?? [])].some(
        (b) => (b.textContent ?? '').trim() === '周会记录',
      ),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  console.log('[interactions] 左栏  折叠状态跨视图保留；再展开文档回来')

  // 文件夹：新建（可多级）、在文件夹里新建文档、非空不能删并说明原因、空文件夹能删
  await clickButton(w.page, { text: '新建文件夹', inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="新文件夹路径"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[aria-label="新文件夹路径"]`, '资料/读书')
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} button[aria-label="在 资料/读书 新建文档"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await w.page.evaluate((sel) => {
    document.querySelector<HTMLButtonElement>(`${sel} button[aria-label="在 资料/读书 新建文档"]`)?.click()
  }, KNOWLEDGE_SECTION)
  await w.page.waitForFunction(
    (sel) => (document.querySelector(sel)?.textContent ?? '').includes('无标题文档'),
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  const createdInFolder = await w.rpc<{ documents: { doc_id: string; title: string; folder: string }[] }>(
    'documents.list',
    { workspace: notesBase.id },
  )
  const folderDoc = createdInFolder.documents.find((doc) => doc.title === '无标题文档')
  assert.equal(folderDoc?.folder, '资料/读书', '「在此新建文档」应把文档建在对应文件夹里')
  const blockedDelete = await w.page.evaluate((sel) => {
    return (
      document
        .querySelector<HTMLButtonElement>(`${sel} button[aria-label="删除文件夹 资料/读书"]`)
        ?.getAttribute('aria-disabled') ?? null
    )
  }, KNOWLEDGE_SECTION)
  assert.equal(blockedDelete, 'true', '非空文件夹的删除应标成不可用')
  await w.page.evaluate((sel) => {
    document.querySelector<HTMLButtonElement>(`${sel} button[aria-label="删除文件夹 资料/读书"]`)?.click()
  }, KNOWLEDGE_SECTION)
  await waitText(w.page, '只能删空文件夹')
  await clickButton(w.page, { text: '新建文件夹', inside: KNOWLEDGE_SECTION })
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[aria-label="新文件夹路径"]`, '空夹')
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} button[aria-label="删除文件夹 空夹"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await w.page.evaluate((sel) => {
    document.querySelector<HTMLButtonElement>(`${sel} button[aria-label="删除文件夹 空夹"]`)?.click()
  }, KNOWLEDGE_SECTION)
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} button[aria-label="删除文件夹 空夹"]`) === null,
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
    await w.page.evaluate(() => [...document.querySelectorAll('button')].some((b) => (b.textContent ?? '').trim() === 'a.ts')),
    false,
    '没展开的 src 里不应该先出现子项（懒加载）',
  )
  await clickButton(w.page, { text: 'src' })
  await waitButton(w.page, { text: 'a.ts' })
  await clickButton(w.page, { text: 'nested' })
  await waitButton(w.page, { text: 'b.ts' })
  await clickButton(w.page, { text: 'src' })
  await w.page.waitForFunction(
    () => ![...document.querySelectorAll('button')].some((b) => (b.textContent ?? '').trim() === 'a.ts' && b.getClientRects().length > 0),
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { text: 'src' })
  await waitButton(w.page, { text: 'a.ts' })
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
  await waitButton(w.page, { text: '重新连上.txt' }, 20_000)
  await waitButton(w.page, { text: 'reconnected.ts' }, 20_000)
  console.log('[interactions] 文件树  WS 重连后展开着的 src 拉到新文件 reconnected.ts')

  await clickButton(w.page, { titleStartsWith: '二进制文件，暂不支持预览' })
  await waitText(w.page, '二进制文件，暂不支持预览：logo.png')
  console.log('[interactions] 文件树  二进制只给一句说明，不开标签')

  // 打开 a.ts（Monaco 首次优化可能整页重载，重试几轮）
  let codeOpened = false
  for (let attempt = 1; attempt <= 3 && !codeOpened; attempt++) {
    await clickButton(w.page, { title: '工作台' })
    await waitButton(w.page, { text: 'src' })
    const hasA = await w.page.evaluate(() =>
      [...document.querySelectorAll('button')].some(
        (b) => (b.textContent ?? '').trim() === 'a.ts' && b.getClientRects().length > 0,
      ),
    )
    if (!hasA) await clickButton(w.page, { text: 'src' })
    await waitButton(w.page, { text: 'a.ts' })
    await clickButton(w.page, { text: 'a.ts' })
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
  assert.equal(
    await w.page.evaluate(() => document.querySelector('[data-slot="knowledge-switcher-trigger"]') === null),
    true,
    '右侧面板不再有知识库切换列表',
  )
  console.log(`[interactions] 右栏  只列全局知识库（全局笔记），不含工作台里的 WemNotes / 周会记录；截图 ${await w.shot('interactions-knowledge')}`)

  // 左侧区块的初始化弹框：焦点在框内 / 空名字有错 / Esc 关闭
  await clickButton(w.page, { text: '初始化', inside: KNOWLEDGE_SECTION })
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

  // ─── 三、单文件：文档树显示「不在知识库」+ 收录弹框 ───
  await clickButton(w.page, { title: '工作台' })
  await waitButton(w.page, { text: '单篇.wemd', inside: FILE_TREE })
  await clickButton(w.page, { text: '单篇.wemd', inside: FILE_TREE })
  await waitText(w.page, '这篇文档不在知识库里')
  await clickButton(w.page, { textIncludes: '收录到知识库…' })
  await waitDialog(w.page, true)
  assert.equal(await focusInside(w.page, '[data-slot="dialog-content"]'), true, '收录弹框打开时焦点应在框内')
  await w.page.keyboard.press('Escape')
  await waitDialog(w.page, false)
  await clickButton(w.page, { textIncludes: '收录到知识库…' })
  await waitDialog(w.page, true)
  await replaceInput(w.page, '#collect-folder', '收录夹')
  await clickButton(w.page, { text: '新建', inside: '[data-slot="dialog-content"]' })
  await waitText(w.page, '已新建文件夹「收录夹」')
  const collectFolders = await w.rpc<{ folders: { path: string }[] }>('documents.list', {
    workspace: globalBase.id,
  })
  assert.equal(
    collectFolders.folders.some((folder) => folder.path === '收录夹'),
    true,
    '收录弹框里「新建」应在选中的知识库里建出文件夹',
  )
  const pressed = await w.page.evaluate(() => {
    const dialog = document.querySelector('[data-slot="dialog-content"]')
    const active = dialog?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]')
    return active?.textContent?.trim() ?? null
  })
  assert.ok(pressed !== null && pressed.includes('全局'), `收录目标应默认选中全局知识库，实际：${pressed}`)
  console.log(`[interactions] 单文件  收录弹框目标默认选中「${pressed}」；截图 ${await w.shot('interactions-collect')}`)
  await w.page.keyboard.press('Escape')
  await waitDialog(w.page, false)

  // ─── 四、设置：分类切换不丢草稿 / 校验 / 外观 / 个人空间 / Esc 焦点 ───
  await clickButton(w.page, { title: '设置' })
  await waitDialog(w.page, true)
  assert.equal(await focusInside(w.page, '[data-slot="dialog-content"]'), true, '设置对话框打开时焦点应在框内')

  await clickButton(w.page, { text: 'Agent' })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-content"]')
      return dialog !== null && !dialog.innerText.includes('读取配置中') && dialog.innerText.includes('保存')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加服务商' })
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
  await clickButton(w.page, { text: '保存' })
  await waitText(w.page, '先选一个默认模型')
  await w.shot('interactions-settings-agent')
  console.log('[interactions] 设置  Agent：加空服务商后有未保存标记；保存前校验报「先选一个默认模型」')

  // 切去 MCP 再回来：模型面板的草稿还在
  await clickButton(w.page, { text: 'MCP' })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector('[data-slot="dialog-content"]')
      return dialog !== null && !(dialog as HTMLElement).innerText.includes('读取配置中')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加 MCP server' })
  await clickButton(w.page, { text: '保存' })
  await waitText(w.page, '第 1 个 server 还没有名字')
  await w.shot('interactions-settings-mcp')
  await clickButton(w.page, { text: '语音' })
  await w.page.waitForFunction(
    () => {
      const dialog = document.querySelector('[data-slot="dialog-content"]')
      return dialog !== null && !(dialog as HTMLElement).innerText.includes('读取配置中')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { textIncludes: '添加 API 服务' })
  await clickButton(w.page, { text: '保存' })
  await waitText(w.page, '每个语音服务的 ID 不能为空')
  await w.shot('interactions-settings-audio')
  console.log('[interactions] 设置  MCP / 语音：空行保存前校验各有明确文案')

  await clickButton(w.page, { text: '外观' })
  await waitText(w.page, '跟随系统')
  await clickButton(w.page, { text: '深色' })
  assert.equal(
    await w.page.evaluate(() => document.documentElement.classList.contains('dark')),
    true,
    '点「深色」应切到深色主题',
  )
  await clickButton(w.page, { text: '跟随系统' })

  await clickButton(w.page, { text: '个人空间' })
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
  await clickButton(w.page, { text: 'Agent' })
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

  // ─── 五、命令面板 ───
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

  // ─── 七、切换工作台：旧库关掉、新区块只列新库；活动旧标签按根懒重开 ───
  await clickButton(w.page, { text: '周会记录', inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    () => {
      const active = document.querySelector('[role="tab"][aria-selected="true"]')
      return (active?.textContent ?? '').includes('周会记录')
    },
    { timeout: WAIT_MS },
  )
  await clickButton(w.page, { title: workbench })
  await waitButton(w.page, { title: workbench2 })
  await clickButton(w.page, { title: workbench2 })
  await w.page.waitForFunction(
    ([sel, oldRoot, newRoot, newDoc]) => {
      const section = document.querySelector(sel)
      if (section === null) return false
      const titles = [...section.querySelectorAll<HTMLButtonElement>('button')].map((b) => b.title)
      return (
        titles.includes(newRoot) &&
        !titles.includes(oldRoot) &&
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
          (b) => b.title === oldRoot,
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
})

console.log(`\n交互回归通过，总用时 ${Math.round(performance.now() - t0)} ms`)
