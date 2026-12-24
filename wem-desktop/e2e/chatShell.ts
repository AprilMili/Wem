/**
 * 对话与外壳的交互回归：node e2e/chatShell.ts
 *
 * 每条断言对应一个现象（切标签串草稿、输入法回车误发、输入历史坏数据、重载后列表卡在骨架、
 * 折叠的侧边栏还能 Tab 进去、标签不可键盘聚焦、拖宽度跟手滞后、Ctrl+W 关标签、拖放落点）。
 * 修之前跑一遍应当多条变红，修之后全绿。
 */
import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { openBlankChat, openChatTab, prepareFolders } from './chatFixtures.ts'

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page

  // ─── 0. 个人空间指到沙箱；先真发一句话建一条会话（daemon 只列有消息的会话）──
  await prepareFolders(w, 'light')
  await openBlankChat(page)
  await page.focus('textarea')
  await w.type('先发一句话，好让会话列进侧栏')
  await page.keyboard.press('Enter')
  await sleep(1800)

  // ─── 1. 重载后会话列表要自己回来（连接打开晚于面板挂载时也不该卡在骨架）───
  await reloadWithSlowNetwork(page)
  const rows = await waitForRows(page, 1, 6_000)
  await restoreNetwork(page)
  assert.equal(rows, 1, '重载后侧栏应列出那条会话：卡在骨架说明「连上补拉」只认注册之后才发生的连接打开')
  console.log('列表  重载后会话自己回到侧栏里')

  // ─── 2. 切标签不串草稿：A 里写了一半，切到 B 不出现，切回 A 还在 ───
  const tabA = await openBlankChat(page)
  await setTextarea(page, '写给 A 的草稿')
  const tabB = await openChatTab(page)
  assert.notEqual(tabA, tabB)
  assert.equal(await textareaValue(page), '', '切到另一个对话后输入框必须是空的（草稿是 A 的）')
  await clickTab(page, tabA)
  assert.equal(await textareaValue(page), '写给 A 的草稿', '切回 A 时草稿还在')
  console.log('草稿  切到 B 不串，切回 A 还在')

  // ─── 3. 输入法组合态里的回车是确认候选词，不是发送 ───
  await clickTab(page, tabB)
  await setTextarea(page, '正在用输入法打字')
  await page.evaluate(dispatchComposingEnter)
  await sleep(200)
  assert.equal(await textareaValue(page), '正在用输入法打字', '组合态的回车不该清掉输入框')
  assert.equal(await countOf(page, '.chat-user'), 0, '组合态的回车不该把消息发出去')
  console.log('输入法 组合态回车不发送')

  // ─── 4. 标签栏键盘：激活的标签可聚焦、方向键换标签、关掉后焦点落到另一个标签 ───
  await clickTab(page, tabA)
  const focusedTab = await page.evaluate(() => {
    const tab = document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')
    if (tab === null) return { role: false, tabIndex: null, focused: false }
    tab.focus()
    return {
      role: true,
      tabIndex: tab.tabIndex,
      focused: document.activeElement === tab,
      tablist: document.querySelector('[role="tablist"]') !== null,
    }
  })
  assert.ok(focusedTab.role, '标签要有 role="tab"')
  assert.ok(focusedTab.tablist, '标签栏要有 role="tablist"')
  assert.equal(focusedTab.focused, true, '激活的标签必须能被键盘聚焦（tabIndex ≥ 0）')
  await page.keyboard.press('ArrowRight')
  await sleep(150)
  assert.equal(await activeTabLike(page), tabB, '方向键右应切到下一个标签')
  // 关掉当前标签：焦点落到剩下的那个标签上，不是掉回 body
  await page.evaluate(() => {
    const close = document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"] button')
    close?.focus()
  })
  await page.keyboard.press('Enter')
  await sleep(250)
  const afterClose = await page.evaluate(() => ({
    tabs: document.querySelectorAll('[role="tab"]').length,
    focusedRole: document.activeElement?.getAttribute('role') ?? null,
  }))
  assert.equal(afterClose.tabs, 1, '关掉一个标签后应剩一个')
  assert.equal(afterClose.focusedRole, 'tab', '关掉标签后焦点应落到剩下的标签上')
  console.log('标签  可聚焦、方向键切换、关闭后焦点回标签')

  // ─── 5. Ctrl+W 关标签（门规里定的快捷键）───
  await page.evaluate(() => document.body.focus())
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyW')
  await page.keyboard.up('Control')
  await sleep(250)
  assert.equal(await page.evaluate(() => document.querySelectorAll('[role="tab"]').length), 0, 'Ctrl+W 应关掉当前标签')
  console.log('快捷键 Ctrl+W 关掉了当前标签')

  // ─── 6. 输入历史坏数据：不校验形状会让发送直接崩掉 ───
  await page.evaluate(() => {
    localStorage.setItem('wem-input-history', JSON.stringify(['甲', 7, { 不是: '字符串' }]))
  })
  await page.reload({ waitUntil: 'load' })
  await page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await sleep(700)
  await openBlankChat(page)
  await page.focus('textarea')
  await page.keyboard.press('ArrowUp')
  await sleep(120)
  assert.equal(await textareaValue(page), '甲', '坏的历史条目要被扔掉，↑ 翻到的只能是字符串')
  await page.keyboard.type('第二句')
  await page.keyboard.press('Enter')
  await sleep(1200)
  assert.equal(await countOf(page, '.chat-user'), 1, '历史坏过之后照样能发消息')
  console.log('历史 坏形状被扔掉，翻历史与发送都正常')

  // ─── 7. 折叠的侧边栏不该能被 Tab 进去 ───
  await page.evaluate(() => {
    // 折叠靠点活动栏的当前项（个人空间或工作台），侧栏头部没有收起钮
    document.querySelector<HTMLElement>('button[title="个人空间"], button[title="工作台"]')?.click()
  })
  await sleep(400)
  const walk = await tabWalk(page, 14)
  const insideSidebar = walk.filter((entry) => entry.inSidebar)
  assert.deepEqual(insideSidebar, [], `折叠的侧边栏里还有可聚焦元素：${JSON.stringify(insideSidebar)}`)
  console.log(`焦点  折叠的侧边栏不在 Tab 顺序里（走过 ${walk.length} 个焦点）`)

  // 再展开：拉回来只能靠活动栏
  await page.evaluate(() => {
    const entry = document.querySelector<HTMLElement>('[title^="个人空间"]')
    entry?.click()
  })
  await sleep(400)

  // ─── 8. 拖侧边栏右边缘改宽度：跟手，不能还在 200ms 的过渡里 ───
  const before = await sidebarWidth(page)
  const handle = await page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[title="拖动调整侧边栏宽度"]')
    if (el === null) return null
    const rect = el.getBoundingClientRect()
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 }
  })
  assert.ok(handle !== null, '侧边栏右缘要有拖动条')
  await page.mouse.move(handle.x, handle.y)
  await page.mouse.down()
  await page.mouse.move(handle.x + 60, handle.y, { steps: 4 })
  await page.mouse.move(handle.x + 60, handle.y)
  const during = await sidebarWidth(page)
  await page.mouse.up()
  await sleep(250)
  const after = await sidebarWidth(page)
  assert.ok(after > before + 50, `拖完宽度应增加 60px：${before} → ${after}`)
  assert.ok(Math.abs(during - after) <= 6, `拖动中宽度应跟手：指针还在拖时 ${during}，松手后 ${after}`)
  console.log(`宽度  拖 60px：${before} → ${during}（拖动中）→ ${after}`)

  // ─── 9. 拖放落点：拖到窗格右缘拆出第二个窗格；拖回中间并入 ───
  // 两个标签才谈得上拆：拖的是自己窗格里的标签，窗格里只剩一个时不给拆（拆完源窗格就没了）
  await openChatTab(page)
  await sleep(250)
  const split = await dragTabTo(page, { edge: 'right' })
  assert.equal(split.panes, 2, `拖到右缘应拆成 2 个窗格，实际 ${split.panes}`)
  const merged = await dragTabTo(page, { edge: 'center', intoFirstPane: true })
  assert.equal(merged.panes, 1, `拖回已有窗格中间应并回 1 个窗格，实际 ${merged.panes}`)
  console.log('拖放  右缘拆出新窗格，中间并回一个窗格')

  // ─── 10. 工作台头部：名字可点，换文件夹后文件树与知识库区块都换成新文件夹的 ───
  const dirA = w.workspaceDir
  const dirB = `${dirA}-b`
  await mkdir(path.join(dirA, '库甲'), { recursive: true })
  await mkdir(path.join(dirB, '库乙'), { recursive: true })
  await writeFile(path.join(dirA, 'only-in-a.txt'), 'a', 'utf8')
  await writeFile(path.join(dirB, 'only-in-b.txt'), 'b', 'utf8')
  await w.rpc('workspaces.init', { path: path.join(dirA, '库甲') })
  await w.rpc('workspaces.init', { path: path.join(dirB, '库乙') })
  await page.evaluate(
    (seed: { personalDir: string; dir: string; recent: string[] }) => {
      localStorage.setItem(
        'wem-folders',
        JSON.stringify({ state: { personalDir: seed.personalDir, dir: seed.dir, recent: seed.recent }, version: 0 }),
      )
    },
    { personalDir: dirA, dir: dirA, recent: [dirA, dirB] },
  )
  await page.reload({ waitUntil: 'load' })
  await page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await sleep(700)
  // 活动栏点「工作台」→ 侧栏切到工作台的文件视图
  await page.evaluate(() => {
    document.querySelector<HTMLElement>('[title^="工作台"]')?.click()
  })
  // 默认靠 rAF 轮询，这个页面的 rAF 会停摆：按间隔轮询
  await page.waitForFunction(() => document.body.innerText.includes('库甲'), { timeout: 10_000, polling: 200 })
  const headerName = await page.evaluate(() => {
    const trigger = document.querySelector<HTMLElement>('button[aria-label="切换工作台文件夹"]')
    return trigger === null ? null : { text: trigger.innerText.trim(), title: trigger.getAttribute('title') }
  })
  assert.ok(headerName !== null, '工作台头部要有可访问名「切换工作台文件夹」的按钮')
  assert.equal(headerName.text, 'workspace', `头部显示工作台名字（不是路径）：${headerName.text}`)
  // 树行把词干和扩展名拆成两个块级子元素，innerText 中间有换行：读 textContent
  const sidebarText = async (): Promise<string> =>
    (
      await page.evaluate(
        () => document.querySelector<HTMLElement>('[data-sidebar="left"]')?.textContent ?? '',
      )
    ).replace(/\s+/g, ' ')
  // 文件树是异步列目录的：知识库区块先出，文件行晚一拍
  await page.waitForFunction(
    () => (document.querySelector<HTMLElement>('[data-sidebar="left"]')?.textContent ?? '').includes('only-in-a.txt'),
    // 默认靠 rAF 轮询，页面不在前台时只评一次；按间隔轮询
    { timeout: 10_000, polling: 200 },
  )
  const sideA = await sidebarText()
  assert.ok(sideA.includes('only-in-a.txt'), '文件树应列出 A 里的文件')
  assert.ok(sideA.includes('库甲') && !sideA.includes('库乙'), '知识库区块应只列 A 的库')
  // 点名字 → 选另一个文件夹
  // 点完立刻走的重渲染会把 DOM 节点换掉：在页面里点，不拿跨两拍的元素句柄
  await page.evaluate(() => {
    document.querySelector<HTMLElement>('button[aria-label="切换工作台文件夹"]')?.click()
  })
  await page.waitForFunction(
    () =>
      Array.from(document.querySelectorAll('ul > li > button')).some(
        (button) => button.textContent?.trim() === 'workspace-b',
      ),
    { timeout: 5_000, polling: 200 },
  )
  await page.evaluate(() => {
    const pick = Array.from(document.querySelectorAll<HTMLElement>('ul > li > button')).find(
      (button) => button.textContent?.trim() === 'workspace-b',
    )
    pick?.click()
  })
  await page.waitForFunction(
    () => document.querySelector('button[aria-label="切换工作台文件夹"]')?.textContent?.trim() === 'workspace-b',
    { timeout: 5_000, polling: 200 },
  )
  await page.waitForFunction(
    () => (document.querySelector<HTMLElement>('[data-sidebar="left"]')?.textContent ?? '').includes('only-in-b.txt'),
    { timeout: 10_000, polling: 200 },
  )
  const sideB = await sidebarText()
  assert.ok(sideB.includes('only-in-b.txt') && !sideB.includes('only-in-a.txt'), '文件树应换成 B 的文件')
  assert.ok(sideB.includes('库乙') && !sideB.includes('库甲'), '知识库区块应换成 B 的库')
  console.log('工作台 点头部的名字换文件夹，树与知识库区块都换成新文件夹的')
})

console.log(`\n对话与外壳的交互回归全绿，总用时 ${Math.round(performance.now() - t0)} ms`)

// ─── 页面侧小工具 ────────────────────────────────────────────────

/** 让重载时的握手慢一点：React 先挂上、会话列表先在「连接未开」时发请求，逼出「连上补拉」的时序 */
async function reloadWithSlowNetwork(page: Page): Promise<void> {
  const cdp = await page.createCDPSession()
  await cdp.send('Network.enable')
  // 只拖慢一点握手：React 仍先挂上（它的 effect 先发 sessions.list 被拒），连接随后才打开
  await cdp.send('Network.emulateNetworkConditions', {
    offline: false,
    latency: 60,
    downloadThroughput: -1,
    uploadThroughput: -1,
  })
  await page.reload({ waitUntil: 'domcontentloaded' })
  await page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0, { timeout: 30_000 })
  ;(page as Page & { __cdp?: unknown }).__cdp = cdp
}

async function restoreNetwork(page: Page): Promise<void> {
  const cdp = (page as Page & { __cdp?: { send(method: string, params: unknown): Promise<unknown> } }).__cdp
  if (cdp === undefined) return
  await cdp.send('Network.emulateNetworkConditions', {
    offline: false,
    latency: 0,
    downloadThroughput: -1,
    uploadThroughput: -1,
  })
}

async function waitForRows(page: Page, want: number, timeoutMs: number): Promise<number> {
  const deadline = Date.now() + timeoutMs
  let rows = 0
  while (Date.now() < deadline) {
    rows = await page.evaluate(() => document.querySelectorAll('ul > li > button').length)
    if (rows >= want) return rows
    await sleep(200)
  }
  return rows
}

async function textareaValue(page: Page): Promise<string> {
  return await page.evaluate(() => document.querySelector<HTMLTextAreaElement>('textarea')?.value ?? '<no textarea>')
}

async function setTextarea(page: Page, text: string): Promise<void> {
  await page.focus('textarea')
  await page.evaluate(() => {
    const el = document.querySelector<HTMLTextAreaElement>('textarea')
    if (el === null) throw new Error('没有输入框')
    el.value = ''
    el.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await page.keyboard.type(text)
}

async function countOf(page: Page, selector: string): Promise<number> {
  return await page.evaluate((sel) => document.querySelectorAll(sel).length, selector)
}

async function clickTab(page: Page, tabId: string): Promise<void> {
  const ok = await page.evaluate((id) => {
    const tab = document.querySelector<HTMLElement>(`[data-tab-id="${id}"]`)
    if (tab === null) return false
    tab.click()
    return true
  }, tabId)
  assert.ok(ok, `找不到标签 ${tabId}`)
  await sleep(250)
}

async function activeTabLike(page: Page): Promise<string> {
  return await page.evaluate(() => {
    const tab = document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')
    return tab?.dataset.tabId ?? 'none'
  })
}

interface WalkEntry {
  label: string
  inSidebar: boolean
}

async function tabWalk(page: Page, steps: number): Promise<WalkEntry[]> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur())
  const out: WalkEntry[] = []
  for (let i = 0; i < steps; i++) {
    await page.keyboard.press('Tab')
    out.push(
      await page.evaluate(() => {
        const el = document.activeElement
        if (el === null || el === document.body) return { label: 'body', inSidebar: false }
        const sidebar = el.closest('[data-sidebar]')
        return {
          label: `${el.tagName.toLowerCase()} ${el.getAttribute('title') ?? ''} ${(el.textContent ?? '').trim().slice(0, 12)}`,
          inSidebar: sidebar !== null,
        }
      }),
    )
  }
  return out
}

async function sidebarWidth(page: Page): Promise<number> {
  return await page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[data-sidebar="left"]')
    return el === null ? -1 : Math.round(el.getBoundingClientRect().width)
  })
}

function dispatchComposingEnter(): void {
  const el = document.querySelector<HTMLTextAreaElement>('textarea')
  if (el === null) throw new Error('没有输入框')
  const event = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true, isComposing: true })
  el.dispatchEvent(event)
}

interface DragOutcome {
  panes: number
}

/** 用合成 DragEvent 直接走窗格的落点逻辑（HTML5 原生 DnD 在无头浏览器里没法从外部驱动） */
async function dragTabTo(page: Page, options: { edge: 'right' | 'center'; intoFirstPane?: boolean }): Promise<DragOutcome> {
  const outcome = await page.evaluate(async (specifier: string, opts: { edge: 'right' | 'center'; intoFirstPane?: boolean }) => {
    const windowMod = (await import(/* @vite-ignore */ specifier)) as {
      useWindowStore: {
        getState(): {
          panes: { tabs: Record<string, { id: string; kind: string; title: string }>; nodes: Record<string, { tabs?: string[] }>; activePaneId: string }
          focusPane(paneId: string): void
        }
      }
    }
    const windowStore = windowMod.useWindowStore
    const panes = windowStore.getState().panes
    // 备一个可拖的对话标签（拖它到目标窗格）
    const tabIds = Object.values(panes.tabs).map((tab) => tab.id)
    const dragging = tabIds.find((id) => Object.values(panes.nodes).some((node) => node.tabs?.includes(id)))
    if (dragging === undefined) throw new Error('没有可拖的标签')
    const paneEls = Array.from(document.querySelectorAll<HTMLElement>('[data-pane-id]'))
    const targetEl = paneEls[opts.intoFirstPane === true ? 0 : paneEls.length - 1]
    if (targetEl === undefined) throw new Error('没有窗格')
    const rect = targetEl.getBoundingClientRect()
    const point =
      opts.edge === 'right'
        ? { x: rect.x + rect.width * 0.97, y: rect.y + rect.height * 0.5 }
        : { x: rect.x + rect.width * 0.5, y: rect.y + rect.height * 0.5 }

    // 先把「正拖着哪个标签」写进 store（真实拖动是 dragstart 里写的）
    ;(windowStore.getState() as unknown as { setDraggingTab(id: string | null): void }).setDraggingTab(dragging)
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
    const dataTransfer = new DataTransfer()
    dataTransfer.setData('application/x-wem-tab', dragging)
    const fire = (type: string): void => {
      targetEl.dispatchEvent(
        new DragEvent(type, { bubbles: true, cancelable: true, clientX: point.x, clientY: point.y, dataTransfer }),
      )
    }
    fire('dragover')
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
    fire('drop')
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
    ;(windowStore.getState() as unknown as { setDraggingTab(id: string | null): void }).setDraggingTab(null)
    const next = windowStore.getState().panes
    const leaves = Object.values(next.nodes).filter((node) => node.tabs !== undefined).length
    return { panes: leaves }
  }, '/src/layout/windowStore.ts', options)
  await sleep(300)
  return outcome
}
