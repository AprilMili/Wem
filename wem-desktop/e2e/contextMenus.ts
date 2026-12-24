/**
 * 右键菜单场景：node e2e/contextMenus.ts（Electron 真机，隔离起法与 e2e/terminal.ts 相同）
 *
 * 走一遍每个面的右键菜单：
 *   1. 标签：右键菜单项齐全；Esc 关掉后焦点回到标签；「在文件树中定位」切到文件视图、展开嵌套目录并滚到可见；
 *      「关闭右侧」只关右边那些标签；
 *   2. 标签条空白处：新建对话 / 新建终端 / 全部关闭；从它新建一条对话标签；
 *   3. 面包屑：某一段「复制路径」进剪贴板，「复制相对路径」进剪贴板；
 *   4. 会话列表：一行右键有「复制会话 ID」「删除对话」；复制会话 ID 进剪贴板（删除要确认，不点）；
 *   5. 对话消息：用户消息右键「复制」把正文写进剪贴板（同时试真剪贴板读回，读得到就比对）；
 *   6. 知识库区头 / 右侧知识库面板 / 终端 / 编辑器块（含选区的「格式」子菜单）；
 *   7. 输入框原生右键菜单（主进程）：非可编辑目标不弹；输入框上弹出剪切/复制/粘贴/全选（经只读的
 *      `menu.editableTrace()` 读出条目——原生菜单是系统窗口，页面截图里看不到它）。
 * 亮色每个面截一张打开的菜单，暗色抽查标签与消息两张。
 *
 * 前置：npm run build（out/main/index.js 要带上本轮的菜单接线）。
 */
import assert from 'node:assert/strict'
import { copyFile, mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

const MENU = '[data-slot="context-menu-content"]'
const BLOCK_MENU = '[data-slot="block-action-menu"]'

const t0 = performance.now()

// ─── 页面侧的小工具 ─────────────────────────────────────────────

/** 右键某个元素的中心（text 给了就选文本里含它的那一个） */
async function rightClick(page: Page, selector: string, text?: string): Promise<void> {
  const point = await page.evaluate(
    (sel: string, needle: string | null) => {
      // 同一个类可能在没显示的窗格里也有：只认看得见的那一个
      const candidates = Array.from(document.querySelectorAll<HTMLElement>(sel)).filter(
        (c) => c.getClientRects().length > 0 && c.getBoundingClientRect().width > 0,
      )
      const el = needle === null ? candidates[0] : candidates.find((c) => (c.textContent ?? '').includes(needle))
      if (el === undefined) throw new Error(`找不到 ${sel}${needle === null ? '' : `（含 ${needle}）`}`)
      el.scrollIntoView({ block: 'nearest' })
      const rect = el.getBoundingClientRect()
      return { x: rect.left + rect.width / 2, y: rect.top + Math.min(rect.height / 2, 14) }
    },
    selector,
    text ?? null,
  )
  await page.mouse.click(point.x, point.y, { button: 'right' })
}

/** 等指定菜单（默认 shadcn ContextMenu 的弹层）出现，交回每一项的可见文字 */
async function waitMenu(page: Page, selector = MENU): Promise<string[]> {
  await page.waitForSelector(selector, { timeout: WAIT_MS })
  return await page.evaluate(
    (sel: string) =>
      Array.from(document.querySelectorAll<HTMLElement>(`${sel} [role="menuitem"]`))
        .filter((el) => el.getClientRects().length > 0)
        .map((el) => (el.textContent ?? '').replace(/\s+/g, ' ').trim()),
    selector,
  )
}

async function waitMenuClosed(page: Page, selector = MENU): Promise<void> {
  await page.waitForFunction((sel: string) => document.querySelector(sel) === null, { timeout: WAIT_MS, polling: 200 }, selector)
  // 节点没了不代表退场动画走完：那会儿页面还挡着指针，下一次右键会被吃掉
  await sleep(300)
}

/** 点菜单里文字含 needle 的那一项，等菜单关掉 */
async function clickMenuItem(page: Page, needle: string, selector = MENU): Promise<void> {
  await page.evaluate(
    (sel: string, text: string) => {
      const items = Array.from(document.querySelectorAll<HTMLElement>(`${sel} [role="menuitem"]`))
      const hit = items.find((item) => (item.textContent ?? '').includes(text))
      if (hit === undefined) throw new Error(`菜单里没有「${text}」：${items.map((i) => i.textContent).join(' | ')}`)
      hit.click()
    },
    selector,
    needle,
  )
  await waitMenuClosed(page, selector)
}

/** 拦一层 navigator.clipboard.writeText：记下每次复制的文本，再照常写进系统剪贴板 */
async function spyClipboard(page: Page): Promise<void> {
  await page.evaluate(() => {
    const clipboard = navigator.clipboard
    const original = clipboard.writeText.bind(clipboard)
    const record: string[] = []
    ;(window as unknown as { __copied: string[] }).__copied = record
    clipboard.writeText = (text: string) => {
      record.push(text)
      return original(text)
    }
  })
}

async function lastCopied(page: Page): Promise<string> {
  return await page.evaluate(() => {
    const record = (window as unknown as { __copied?: string[] }).__copied ?? []
    return record[record.length - 1] ?? ''
  })
}

/** 真剪贴板读回：Electron 里读得到就返回文本，读不到（没权限）返回 null */
async function readRealClipboard(page: Page): Promise<string | null> {
  return await page.evaluate(() =>
    navigator.clipboard.readText().then(
      (text) => text,
      () => null,
    ),
  )
}

async function tabCount(page: Page): Promise<number> {
  return await page.evaluate(() => document.querySelectorAll('[role="tab"]').length)
}

/** 点标题含 part 的标签（不激活别的内容） */
async function clickTab(page: Page, part: string): Promise<void> {
  await page.evaluate((text: string) => {
    const hit = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((el) =>
      (el.textContent ?? '').includes(text),
    )
    if (hit === undefined) throw new Error(`没有含「${text}」的标签`)
    hit.click()
  }, part)
}

async function waitTabs(page: Page, count: number): Promise<void> {
  await page.waitForFunction((n: number) => document.querySelectorAll('[role="tab"]').length === n, { timeout: WAIT_MS }, count)
}

/**
 * 重载后等布局水合落定：windowStore 的布局是异步经 preload 读回来的（`layout.read`），
 * 读完会覆盖侧栏视图。太快点活动栏会被它盖回去，所以先等一会儿再操作
 */
async function waitHydrated(): Promise<void> {
  await sleep(700)
}

/** 切到工作台文件视图（水合晚了会盖回个人空间，没看到文件树就再点一次） */
async function openWorkbench(page: Page): Promise<void> {
  for (let attempt = 0; attempt < 8; attempt++) {
    await clickRail(page, '工作台')
    await sleep(400)
    if (await page.evaluate(() => document.querySelector('[data-section="file-tree"]') !== null)) return
  }
  throw new Error('切到工作台后文件树没有出现')
}

/** 点活动栏上标题以 needle 开头的按钮（工作台 / 知识库…）——开头匹配，别误点「在…下初始化知识库」 */
async function clickRail(page: Page, needle: string): Promise<void> {
  await page.evaluate((text: string) => {
    const hit = [...document.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) =>
        ((button.getAttribute('title') ?? '').startsWith(text) ||
          (button.getAttribute('aria-label') ?? '').startsWith(text)) &&
        button.getClientRects().length > 0,
    )
    if (hit === undefined) throw new Error(`活动栏上没有「${text}」`)
    hit.click()
  }, needle)
}

/** 点侧栏里文字正好是 needle 的按钮 */
async function clickButtonByText(page: Page, needle: string): Promise<void> {
  await page.evaluate((text: string) => {
    const hit = [...document.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) => (button.textContent ?? '').trim() === text && button.getClientRects().length > 0,
    )
    if (hit === undefined) throw new Error(`页面上没有按钮「${text}」`)
    hit.click()
  }, needle)
}

async function waitTreeReady(page: Page): Promise<void> {
  await page.waitForFunction(() => document.querySelector('[data-tree-path]') !== null, { timeout: WAIT_MS })
}

async function treeHasRow(page: Page, endsWith: string): Promise<boolean> {
  return await page.evaluate(
    (suffix: string) =>
      [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].some((el) =>
        (el.dataset['treePath'] ?? '').replace(/\\/g, '/').endsWith(suffix),
      ),
    endsWith,
  )
}

async function waitTreeRow(page: Page, endsWith: string): Promise<void> {
  await page.waitForFunction(
    (suffix: string) =>
      [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].some((el) =>
        (el.dataset['treePath'] ?? '').replace(/\\/g, '/').endsWith(suffix),
      ),
    { timeout: WAIT_MS },
    endsWith,
  )
}

// ─── 场景 ───────────────────────────────────────────────────────

await withWem(
  async (w) => {
    const page = w.page
    const workbench = w.workspaceDir
    const personal = path.join(path.dirname(workbench), 'personal-space')
    const target = path.join(workbench, 'probe', 'menu-target.txt')
    const docPath = path.join(workbench, 'menu-doc.wemd')
    const bulk0 = path.join(workbench, 'bulk-00.txt')
    const bulk1 = path.join(workbench, 'bulk-01.txt')

    // ── 0. 夹具：一个嵌套文件（展开/滚动用）+ 一堆同级文件（把目标顶出首屏）+ 一篇单文件笔记 ──
    await mkdir(path.join(workbench, 'probe'), { recursive: true })
    await writeFile(target, 'hello breadcrumb\n')
    for (let i = 0; i < 36; i++) {
      await writeFile(path.join(workbench, `bulk-${String(i).padStart(2, '0')}.txt`), `bulk ${i}\n`)
    }
    // .wemd 是文档包，不是纯文本：在个人空间的知识库里建一篇带段落块的，再把文件拷到工作台根上当单文件笔记
    // （与 e2e/standalone.ts 同一条路）
    await mkdir(personal, { recursive: true })
    const { workspace: personalBase } = await w.rpc<{ workspace: { id: string } }>('workspaces.init', { path: personal })
    const { document: docSource } = await w.rpc<{ document: { id: string } }>('documents.create', {
      workspace: personalBase.id,
      title: 'menu-doc',
    })
    await w.rpc('blocks.insert', {
      workspace: personalBase.id,
      doc_id: docSource.id,
      block: { id: 'p1', type: 'paragraph', content: '这一段用来右键。' },
    })
    await copyFile(path.join(personal, 'menu-doc.wemd'), docPath)

    await page.evaluate(
      (space: string, dir: string, layoutJson: string) => {
        localStorage.setItem(
          'wem-folders',
          JSON.stringify({ state: { personalDir: space, dir, recent: [dir] }, version: 0 }),
        )
        localStorage.setItem('wem-theme', 'light')
        const bridge = (window as unknown as { wem?: { layout?: { write(json: string): Promise<void> } } }).wem
        if (bridge?.layout === undefined) throw new Error('没有 layout 桥')
        // 预置窗格布局：四张标签（目标文件、单文件笔记、两个同级代码文件），侧栏在文件视图；
        // 省得靠点文件树开标签（树的交互归另一条线，这里只验定位到树的那一项）
        return bridge.layout.write(layoutJson)
      },
      personal,
      workbench,
      JSON.stringify({
        pane: {
          nodes: {
            'pane-1': { id: 'pane-1', tabs: [target, docPath, bulk0, bulk1], activeTabId: target },
          },
          rootId: 'pane-1',
          activePaneId: 'pane-1',
          tabs: {
            [target]: { id: target, kind: 'code', title: 'menu-target.txt', filePath: target },
            [docPath]: { id: docPath, kind: 'note', title: 'menu-doc.wemd', filePath: docPath },
            [bulk0]: { id: bulk0, kind: 'code', title: 'bulk-00.txt', filePath: bulk0 },
            [bulk1]: { id: bulk1, kind: 'code', title: 'bulk-01.txt', filePath: bulk1 },
          },
        },
        right: { view: 'knowledge', collapsed: true },
        sidebar: { view: 'files', collapsed: false, width: 260 },
        rightSidebarWidth: 300,
      }),
    )
    await reloadPage(page)
    await waitHydrated()
    await waitTabs(page, 4)
    await waitTreeReady(page)
    await spyClipboard(page)

    // ── 1. 起点：probe 收着（目标文件那一行不在树里），激活的是目标文件标签 ──
    assert.equal(await tabCount(page), 4)
    assert.equal(await treeHasRow(page, '/probe/menu-target.txt'), false, '起点时嵌套目录应收起')
    // 重载后布局一水合激活标签就挂了 FileEditor，那时 WS 可能还没连上，首读会报「WS 未连接」；
    // 切走再切回来重新挂载就读得开（人的动作也是这样）
    await clickTab(page, 'bulk-00.txt')
    await sleep(150)
    await clickTab(page, 'menu-target.txt')
    await page.waitForFunction(() => document.querySelector('nav[data-slot="breadcrumb"]') !== null, {
      timeout: WAIT_MS,
    })

    // ── 2. 标签：菜单项、Esc 还焦点、在文件树中定位、关闭右侧 ────
    await rightClick(page, '[role="tab"]', 'menu-target.txt')
    const tabItems = await waitMenu(page)
    for (const expected of ['关闭', '关闭其它', '关闭右侧', '全部关闭', '复制路径', '在文件树中定位']) {
      assert.ok(tabItems.some((item) => item.includes(expected)), `标签菜单里应有「${expected}」：${tabItems.join(' | ')}`)
    }
    console.log(`[菜单] 文件标签右键：${tabItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-tab-menu-light')}`)
    await clickMenuItem(page, '在文件树中定位')

    await waitTreeRow(page, '/probe/menu-target.txt')
    const revealed = await page.evaluate(() => {
      const row = [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].find((el) =>
        (el.dataset['treePath'] ?? '').replace(/\\/g, '/').endsWith('/probe/menu-target.txt'),
      )
      const parent = [...document.querySelectorAll<HTMLElement>('[data-tree-path]')].find((el) =>
        (el.dataset['treePath'] ?? '').replace(/\\/g, '/').endsWith('/probe'),
      )
      const scroller = row?.closest<HTMLElement>('.overflow-y-auto') ?? null
      if (row === null || row === undefined || scroller === null) return { ok: false, reason: '没有行或滚动容器' }
      const box = scroller.getBoundingClientRect()
      const rect = row.getBoundingClientRect()
      return {
        ok: rect.top >= box.top - 1 && rect.bottom <= box.bottom + 1,
        expanded: parent?.dataset['treeExpanded'] === 'true',
        top: Math.round(rect.top - box.top),
        scrollTop: Math.round(scroller.scrollTop),
      }
    })
    assert.ok(revealed.ok, `在文件树中定位后目标行应在树的可视区里：${JSON.stringify(revealed)}`)
    assert.equal(revealed.expanded, true, '在文件树中定位应展开父目录')
    console.log(`[菜单] 在文件树中定位：展开父目录并滚到（行距视口顶 ${revealed.top}px，scrollTop ${revealed.scrollTop}）`)

    // Esc 关掉菜单、焦点回到标签
    await rightClick(page, '[role="tab"]', 'bulk-01.txt')
    await waitMenu(page)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)
    const focused = await page.evaluate(() => ({
      role: document.activeElement?.getAttribute('role'),
      tabId: document.activeElement?.getAttribute('data-tab-id') ?? '',
    }))
    assert.equal(focused.role, 'tab', 'Esc 关掉菜单后焦点应回到标签上')
    assert.ok(focused.tabId.replace(/\\/g, '/').endsWith('/bulk-01.txt'), `焦点应落在 bulk-01 标签：${focused.tabId}`)
    console.log('[菜单] Esc 关菜单，焦点回到触发它的标签')

    // 关闭右侧：在 bulk-00 上右键 → bulk-01 关掉
    await rightClick(page, '[role="tab"]', 'bulk-00.txt')
    await waitMenu(page)
    await clickMenuItem(page, '关闭右侧')
    await waitTabs(page, 3)
    const remaining = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>('[role="tab"]')].map((el) => (el.textContent ?? '').trim()),
    )
    assert.equal(remaining.length, 3)
    assert.ok(remaining.some((title) => title.includes('bulk-00.txt')), `bulk-00 应还在：${remaining.join(' / ')}`)
    assert.ok(remaining.some((title) => title.includes('menu-target.txt')), `menu-target 应还在：${remaining.join(' / ')}`)
    assert.ok(remaining.some((title) => title.includes('menu-doc.wemd')), `menu-doc 在左边应还在：${remaining.join(' / ')}`)
    assert.equal(remaining.some((title) => title.includes('bulk-01.txt')), false, 'bulk-01 在右侧，应被关掉')
    console.log(`[菜单] 关闭右侧：剩余标签 ${remaining.join(' / ')}`)

    // ── 3. 面包屑：复制路径 / 复制相对路径 ───────────────────────
    await clickTab(page, 'menu-target.txt')
    await page.waitForFunction(() => document.querySelector('nav[data-slot="breadcrumb"]') !== null, {
      timeout: WAIT_MS,
    })
    await rightClick(page, 'nav[data-slot="breadcrumb"] [aria-current="page"]')
    const crumbItems = await waitMenu(page)
    assert.deepEqual(crumbItems, ['复制路径', '复制相对路径'])
    console.log(`[菜单] 面包屑文件名右键：${crumbItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-breadcrumb-menu-light')}`)
    await clickMenuItem(page, '复制路径')
    const copiedPath = await lastCopied(page)
    assert.equal(copiedPath, target, '面包屑「复制路径」应复制文件的绝对路径')
    assert.equal(await readRealClipboard(page), target, '系统剪贴板里应就是这条路径')
    await rightClick(page, 'nav[data-slot="breadcrumb"] [aria-current="page"]')
    await waitMenu(page)
    await clickMenuItem(page, '复制相对路径')
    assert.equal(await lastCopied(page), 'probe/menu-target.txt', '面包屑「复制相对路径」应相对工作台文件夹')
    console.log('[菜单] 面包屑复制路径 / 复制相对路径都进了剪贴板')

    // ── 4. 会话列表：行右键（复制会话 ID / 删除对话）─────────────
    const { session_id: sessionId } = await w.rpc<{ session_id: string }>('sessions.create', { folder: workbench })
    // daemon 只列「有消息」的会话（列表读 DB 索引行，光建会话不落行）：发一句，模型没配会报错，消息照样记下
    await w.rpc('session.send', { session_id: sessionId, message: '列表里的会话' })
    for (let waited = 0; ; waited += 200) {
      const listed = await w.rpc<{ sessions: Array<{ id: string }> }>('sessions.list', {})
      if (listed.sessions.some((item) => item.id === sessionId)) break
      if (waited > WAIT_MS) throw new Error(`会话 ${sessionId} 发过一句话之后仍没进 sessions.list`)
      await sleep(200)
    }
    await clickButtonByText(page, '对话')
    await page.waitForFunction(
      () => document.querySelectorAll('[data-sidebar="left"] li button').length > 0,
      { timeout: WAIT_MS },
    )
    await rightClick(page, '[data-sidebar="left"] li button')
    const sessionItems = await waitMenu(page)
    assert.ok(sessionItems.some((item) => item.includes('复制会话 ID')), `会话行菜单里应有复制会话 ID：${sessionItems.join(' | ')}`)
    assert.ok(sessionItems.some((item) => item.includes('删除对话')), `会话行菜单里应有删除对话：${sessionItems.join(' | ')}`)
    console.log(`[菜单] 会话行右键：${sessionItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-session-menu-light')}`)
    await clickMenuItem(page, '复制会话 ID')
    assert.equal(await lastCopied(page), sessionId, '会话行「复制会话 ID」应复制会话 id')
    // 空白处右键：新建对话
    const listBlankPoint = await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>('[data-sidebar="left"] [data-slot="context-menu-trigger"]')
      if (container === null) throw new Error('会话列表没有空白区')
      const box = container.getBoundingClientRect()
      return { x: box.left + box.width / 2, y: box.bottom - 30 }
    })
    await page.mouse.click(listBlankPoint.x, listBlankPoint.y, { button: 'right' })
    const listBlankItems = await waitMenu(page)
    assert.ok(listBlankItems.some((item) => item.includes('新建对话')), `列表空白菜单里应有新建对话：${listBlankItems.join(' | ')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)
    console.log(`[菜单] 会话列表空白处右键：${listBlankItems.join(' / ')}`)

    // ── 5. 标签条空白处：新建对话（顺手开一条真会话）─────────────
    const stripPoint = await page.evaluate(() => {
      const list = document.querySelector<HTMLElement>('[role="tablist"]')
      if (list === null) throw new Error('没有标签条')
      const box = list.getBoundingClientRect()
      const y = box.top + box.height / 2
      // 标签多了会把横条滚满，所以扫一遍找落在标签条上、又不在任何标签/按钮上的那一段空白，取中点
      let best: { x: number; run: number } | null = null
      let runStart: number | null = null
      for (let x = box.left + 2; x < box.right - 2; x += 4) {
        const hit = document.elementFromPoint(x, y)
        const blank = hit !== null && list.contains(hit) && hit.closest('[role="tab"], button') === null
        if (blank && runStart === null) runStart = x
        if ((!blank || x + 4 >= box.right - 2) && runStart !== null) {
          const end = blank ? x + 4 : x - 4
          if (best === null || end - runStart > best.run) best = { x: (runStart + end) / 2, run: end - runStart }
          runStart = null
        }
      }
      if (best === null) throw new Error('标签条上没有空白处可右键')
      return { x: best.x, y }
    })
    await page.mouse.click(stripPoint.x, stripPoint.y, { button: 'right' })
    const stripItems = await waitMenu(page)
    for (const expected of ['新建对话', '新建终端', '全部关闭']) {
      assert.ok(stripItems.some((item) => item.includes(expected)), `标签条菜单里应有「${expected}」：${stripItems.join(' | ')}`)
    }
    console.log(`[菜单] 标签条空白处右键：${stripItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-strip-menu-light')}`)
    await clickMenuItem(page, '新建对话')
    await page.waitForSelector('textarea', { timeout: WAIT_MS })
    await waitTabs(page, 4)

    // ── 6. 对话消息：右键「复制」进剪贴板 ────────────────────────
    const message = '右键复制这段消息'
    await page.click('textarea')
    await page.keyboard.type(message)
    await page.keyboard.press('Enter')
    await page.waitForFunction(
      (text: string) => (document.querySelector('.chat-user')?.textContent ?? '').includes(text),
      { timeout: WAIT_MS },
      message,
    )
    await rightClick(page, '.chat-user [data-slot="context-menu-trigger"]')
    const messageItems = await waitMenu(page)
    assert.deepEqual(messageItems, ['复制'])
    console.log(`[菜单] 用户消息右键：${messageItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-message-menu-light')}`)
    await clickMenuItem(page, '复制')
    assert.equal(await lastCopied(page), message, '消息「复制」应把正文写进剪贴板')
    const real = await readRealClipboard(page)
    if (real !== null) assert.equal(real, message, '系统剪贴板里应是这条消息')
    console.log(`[菜单] 消息「复制」进剪贴板（真剪贴板读回：${real === null ? '读不到，隔了一层记录' : '一致'}）`)

    // ── 7. 知识库区头 / 右侧知识库面板 ───────────────────────────
    await openWorkbench(page)
    await page.waitForSelector('[data-section="workspace-knowledge"]', { timeout: WAIT_MS })
    await rightClick(page, '[data-section="workspace-knowledge"] > div:first-child')
    const knowledgeItems = await waitMenu(page)
    for (const expected of ['初始化知识库', '刷新', '复制路径']) {
      assert.ok(knowledgeItems.some((item) => item.includes(expected)), `知识库区头菜单里应有「${expected}」：${knowledgeItems.join(' | ')}`)
    }
    console.log(`[菜单] 知识库区头右键：${knowledgeItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-knowledge-menu-light')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)

    await clickRail(page, '知识库')
    await page.waitForFunction(
      () => (document.querySelector<HTMLElement>('[data-sidebar="right"]')?.offsetWidth ?? 0) > 0,
      { timeout: WAIT_MS },
    )
    await sleep(300)
    const rightPoint = await page.evaluate(() => {
      const panel = document.querySelector<HTMLElement>('[data-sidebar="right"] [data-slot="context-menu-trigger"]')
      if (panel === null) throw new Error('右侧知识库面板没有右键区')
      const box = panel.getBoundingClientRect()
      return { x: box.left + box.width / 2, y: box.bottom - 24 }
    })
    await page.mouse.click(rightPoint.x, rightPoint.y, { button: 'right' })
    const rightItems = await waitMenu(page)
    assert.ok(rightItems.some((item) => item.includes('刷新')), `右侧面板菜单里应有刷新：${rightItems.join(' | ')}`)
    console.log(`[菜单] 右侧知识库面板右键：${rightItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-rightbar-menu-light')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)
    await clickRail(page, '知识库')

    // ── 8. 终端：标签菜单 + 正文菜单 ─────────────────────────────
    await openWorkbench(page)
    await page.waitForSelector('[data-section="file-tree"]', { timeout: WAIT_MS })
    await waitTreeReady(page)
    await page.evaluate(() => {
      document.querySelector<HTMLButtonElement>('[data-section="file-tree"] button[aria-label="终端"]')?.click()
    })
    await page.waitForFunction(() => document.querySelector('.xterm') !== null, { timeout: WAIT_MS })
    await page.waitForFunction(
      () => (document.querySelector('[role="tab"][aria-selected="true"]')?.textContent ?? '').includes('终端'),
      { timeout: WAIT_MS },
    )
    await rightClick(page, '[role="tab"]', '终端')
    const terminalTabItems = await waitMenu(page)
    for (const expected of ['重新打开', '清屏', '关闭']) {
      assert.ok(terminalTabItems.some((item) => item.includes(expected)), `终端标签菜单里应有「${expected}」：${terminalTabItems.join(' | ')}`)
    }
    console.log(`[菜单] 终端标签右键：${terminalTabItems.join(' / ')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)
    await rightClick(page, '[data-terminal] [data-slot="context-menu-trigger"]')
    const terminalItems = await waitMenu(page)
    for (const expected of ['复制', '粘贴', '全选', '清屏', '重新打开', '关闭标签']) {
      assert.ok(terminalItems.some((item) => item.includes(expected)), `终端正文菜单里应有「${expected}」：${terminalItems.join(' | ')}`)
    }
    console.log(`[菜单] 终端正文右键：${terminalItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-terminal-menu-light')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)

    // ── 9. 编辑器块：块菜单 + 选区「格式」子菜单 ─────────────────
    await clickTab(page, 'menu-doc.wemd')
    await page.waitForSelector('[data-block-type="paragraph"] [contenteditable="true"]', { timeout: WAIT_MS })
    await rightClick(page, '[data-block-type="paragraph"] [contenteditable="true"]')
    await page.waitForSelector(BLOCK_MENU, { timeout: WAIT_MS })
    const blockItems = await page.evaluate(
      (sel: string) =>
        [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].map((el) => (el.textContent ?? '').trim()),
      BLOCK_MENU,
    )
    for (const expected of ['复制', '剪切', '复制块 ID', '复制为副本', '转换为…', '删除']) {
      assert.ok(blockItems.some((item) => item.startsWith(expected)), `块菜单里应有「${expected}」：${blockItems.join(' | ')}`)
    }
    assert.equal(blockItems.some((item) => item === '格式'), false, '没选文字时不该出现「格式」')
    console.log(`[菜单] 编辑器块右键（无选区）：${blockItems.join(' / ')}`)
    await page.keyboard.press('Escape')
    await page.waitForFunction((sel: string) => document.querySelector(sel) === null, { timeout: WAIT_MS }, BLOCK_MENU)

    // 选中段落前两个字，再右键选区：出现「格式」子菜单
    const selectionPoint = await page.evaluate(() => {
      const editable = document.querySelector<HTMLElement>('[data-block-type="paragraph"] [contenteditable="true"]')
      const text = editable?.firstChild
      if (editable === null || editable === undefined || text === null || text === undefined) {
        throw new Error('段落里没有文字节点')
      }
      const range = document.createRange()
      range.setStart(text, 0)
      range.setEnd(text, 2)
      const selection = window.getSelection()
      if (selection === null) throw new Error('拿不到选区')
      selection.removeAllRanges()
      selection.addRange(range)
      const rect = range.getBoundingClientRect()
      return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
    })
    await page.mouse.click(selectionPoint.x, selectionPoint.y, { button: 'right' })
    await page.waitForSelector(BLOCK_MENU, { timeout: WAIT_MS })
    // 菜单被夹回视口后可能正好落在光标下面，光标停在哪一行就不会自动展开那一行的子菜单——
    // 先把指针挪到角落，再从「格式」那一行的左边横着进菜单，别路过「转换为…」
    await page.mouse.move(4, 4)
    await sleep(150)
    const formatButton = await page.evaluate((sel: string) => {
      const button = [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].find((el) =>
        (el.textContent ?? '').trim().startsWith('格式'),
      )
      if (button === undefined) throw new Error(`块菜单里没有「格式」`)
      const rect = button.getBoundingClientRect()
      return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
    }, BLOCK_MENU)
    await page.mouse.move(formatButton.x - 180, formatButton.y)
    await page.mouse.move(formatButton.x, formatButton.y, { steps: 3 })
    try {
      await page.waitForFunction(
        (sel: string) => [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].some((el) => (el.textContent ?? '').trim().startsWith('加粗')),
        { timeout: WAIT_MS },
        BLOCK_MENU,
      )
    } catch (error) {
      console.log(`[菜单] 调试截图  ${await w.shot('ctx-editor-debug')}`)
      const state = await page.evaluate(
        (sel: string, point: { x: number; y: number }) => {
          const menu = document.querySelector<HTMLElement>(sel)
          const hit = document.elementFromPoint(point.x, point.y) as HTMLElement | null
          return {
            point,
            viewport: { width: window.innerWidth, height: window.innerHeight },
            submenus: [...document.querySelectorAll<HTMLElement>('[data-slot="block-action-submenu"]')].map((sub) => {
              const rect = sub.getBoundingClientRect()
              return `${(sub.textContent ?? '').trim().slice(0, 12)}@${Math.round(rect.left)},${Math.round(rect.top)}`
            }),
            hit: hit === null ? 'null' : `${hit.tagName}.${String(hit.className).slice(0, 60)}`,
            menuText: menu?.innerText ?? 'no menu',
          }
        },
        BLOCK_MENU,
        formatButton,
      )
      throw new Error(`悬停「格式」后子菜单没出来：${JSON.stringify(state)}`, { cause: error })
    }
    const formatItems = await page.evaluate(
      (sel: string) =>
        [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)]
          .map((el) => (el.textContent ?? '').trim())
          .filter((text) => text.startsWith('加粗') || text.startsWith('斜体') || text.startsWith('行内代码') || text.startsWith('清除格式')),
      BLOCK_MENU,
    )
    console.log(`[菜单] 编辑器选区「格式」子菜单：${formatItems.join(' / ')}`)
    console.log(`[菜单] 截图  ${await w.shot('ctx-editor-menu-light')}`)

    // 点「加粗」：选中文字包进 strong，块正文里看得见
    await page.evaluate((sel: string) => {
      const button = [...document.querySelectorAll<HTMLButtonElement>(`${sel} button`)].find((el) =>
        (el.textContent ?? '').trim().startsWith('加粗'),
      )
      button?.click()
    }, BLOCK_MENU)
    await page.waitForFunction(
      () => document.querySelector('[data-block-type="paragraph"] [contenteditable="true"] strong') !== null,
      { timeout: WAIT_MS },
    )
    console.log('[菜单] 选区「加粗」：段落里包出 <strong>')

    // ── 10. 暗色抽查：标签菜单与消息菜单 ─────────────────────────
    await sleep(800)
    await page.evaluate(() => localStorage.setItem('wem-theme', 'dark'))
    await reloadPage(page)
    await waitHydrated()
    await page.waitForFunction(() => document.querySelectorAll('[role="tab"]').length === 4, { timeout: WAIT_MS })
    await rightClick(page, '[role="tab"]')
    await waitMenu(page)
    console.log(`[菜单] 截图  ${await w.shot('ctx-tab-menu-dark')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)
    await page.evaluate(() => {
      const hit = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((el) =>
        (el.getAttribute('data-tab-id') ?? '').startsWith('chat:'),
      )
      if (hit === undefined) throw new Error('没有对话标签')
      hit.click()
    })
    await page.waitForFunction(
      () =>
        Array.from(document.querySelectorAll<HTMLElement>('.chat-user')).some((el) => el.getBoundingClientRect().width > 0),
      { timeout: WAIT_MS, polling: 200 },
    )
    // 触发器是气泡不是整行：行右对齐，行的几何中心可能落在气泡左边的空白上
    await rightClick(page, '.chat-user [data-slot="context-menu-trigger"]')
    await waitMenu(page)
    console.log(`[菜单] 截图  ${await w.shot('ctx-message-menu-dark')}`)
    await page.keyboard.press('Escape')
    await waitMenuClosed(page)

    // ── 11. 输入框原生右键菜单（主进程弹的系统菜单）──────────────
    const editableTrace = (): Promise<unknown> =>
      page.evaluate(async () => {
        const bridge = (window as unknown as { wem?: { menu?: { editableTrace?: () => Promise<unknown> } } }).wem
        if (bridge?.menu?.editableTrace === undefined) throw new Error('没有 preload 菜单桥')
        return bridge.menu.editableTrace()
      })
    // 非可编辑目标：空白处右键，不该弹原生菜单
    const blankPoint = await page.evaluate(() => {
      const area = document.querySelector<HTMLElement>('.chat-entries')
      if (area === null) throw new Error('没有对话内容区')
      const box = area.getBoundingClientRect()
      return { x: box.left + 4, y: box.top + 8 }
    })
    await page.mouse.click(blankPoint.x, blankPoint.y, { button: 'right' })
    await sleep(600)
    assert.equal(await editableTrace(), null, '非可编辑目标上右键不该弹原生菜单')
    console.log('[原生菜单] 非可编辑目标：不弹')

    // 输入框上右键：剪切 / 复制 / 粘贴 / 全选（原生菜单是系统窗口，页面截图拍不到它）
    const textareaPoint = await page.evaluate(() => {
      const area = document.querySelector<HTMLTextAreaElement>('textarea')
      if (area === null) throw new Error('没有输入框')
      const box = area.getBoundingClientRect()
      return { x: box.left + box.width / 2, y: box.top + box.height / 2 }
    })
    await page.mouse.click(textareaPoint.x, textareaPoint.y, { button: 'right' })
    await page.waitForFunction(
      async () => {
        const bridge = (window as unknown as { wem?: { menu?: { editableTrace?: () => Promise<unknown> } } }).wem
        return (await bridge?.menu?.editableTrace?.()) != null
      },
      { timeout: WAIT_MS, polling: 250 },
    )
    const entries = (await editableTrace()) as Array<{ role: string; label: string; enabled: boolean }>
    assert.deepEqual(
      entries.map((entry) => [entry.role, entry.label]),
      [
        ['cut', '剪切'],
        ['copy', '复制'],
        ['paste', '粘贴'],
        ['selectAll', '全选'],
      ],
      '输入框原生右键菜单应是剪切 / 复制 / 粘贴 / 全选',
    )
    console.log(`[原生菜单] 输入框右键：${entries.map((entry) => `${entry.label}${entry.enabled ? '' : '（禁用）'}`).join(' / ')}`)
  },
  { renderer: 'prod', app: 'electron' },
)

console.log(`\n右键菜单场景通过（Electron 真机），总用时 ${Math.round(performance.now() - t0)} ms`)