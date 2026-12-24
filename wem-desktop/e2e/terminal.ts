/**
 * 终端标签场景：node e2e/terminal.ts（Electron 模式，node-pty 跑在真正的主进程里）
 *
 * 1. 沙箱工作台文件夹设为工作台（localStorage 的 wem-folders）并重载；
 * 2. 文件树头部点「终端」图标钮 → 终端标签出现、xterm 挂上（懒加载块到了）；
 * 3. 点终端、键入 echo wem-terminal-ok 回车 → xterm 的某一行就是 wem-terminal-ok；
 * 4. 关标签 → 主进程终端数归零（只读的 terminal.debugCount）；
 * 5. 再开一个终端然后整页重载 → 主进程终端数也归零（重载收掉旧页的终端）。
 *
 * 纯浏览器模式起不了 pty（没有 preload 桥），所以这里是 Electron 真机；起不来最常见的
 * 原因是本机已经开着一个桌面端（单实例锁），或者 out/main/index.js 没构建过。
 */
import assert from 'node:assert/strict'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

const SENTINEL = 'wem-terminal-ok'
const TERMINAL_BUTTON = '[data-section="file-tree"] button[aria-label="终端"]'

const t0 = performance.now()

await withWem(
  async (w) => {
    // 沙箱文件夹设成工作台（文件夹存储走 localStorage，与 fileViewer 同一套种子）
    await w.page.evaluate(
      (value) => localStorage.setItem('wem-folders', JSON.stringify({ state: value, version: 0 })),
      { personalDir: w.dataDir, dir: w.workspaceDir, recent: [w.workspaceDir] },
    )
    await reloadPage(w.page)

    // 活动栏切到工作台 → 文件树头里的终端钮可点
    await w.page.evaluate(() => {
      const hit = [...document.querySelectorAll<HTMLElement>('button')].find(
        (button) => button.getAttribute('title') === '工作台' && button.getClientRects().length > 0,
      )
      if (hit === undefined) throw new Error('活动栏上没有「工作台」')
      hit.click()
    })
    await w.page.waitForFunction(
      (selector) => {
        const button = document.querySelector<HTMLButtonElement>(selector)
        return button !== null && !button.disabled && button.getClientRects().length > 0
      },
      { timeout: WAIT_MS },
      TERMINAL_BUTTON,
    )

    // ─── 1. 从文件树头部终端钮开一个终端 ─────────────────────────
    await w.page.evaluate((selector) => {
      const button = document.querySelector<HTMLButtonElement>(selector)
      if (button === null) throw new Error('文件树头部没有终端钮')
      if (button.disabled) throw new Error(`终端钮被禁用：${button.getAttribute('title') ?? ''}`)
      button.click()
    }, TERMINAL_BUTTON)
    await w.page.waitForFunction(
      () => {
        const tab = document.querySelector('[role="tab"][aria-selected="true"]')
        return (tab?.textContent ?? '').includes('终端') && document.querySelector('.xterm') !== null
      },
      { timeout: WAIT_MS },
    )
    console.log('[terminal] 终端标签已打开：文件树头部终端钮 → 标签 + xterm（懒加载块到了）')

    // ─── 2. 键入 echo，等屏幕上的输出行 ───────────────────────────
    await w.page.click('[data-terminal]')
    // 等 PowerShell 出第一行字（横幅或提示符）再敲，别在 shell 还没起来时把键入丢了
    await w.page.waitForFunction(
      () => (document.querySelector('.xterm-rows')?.textContent ?? '').trim().length > 0,
      { timeout: WAIT_MS },
    )
    await w.page.keyboard.type(`echo ${SENTINEL}`)
    await w.page.keyboard.press('Enter')
    await w.page.waitForFunction(
      (sentinel) => {
        const rows = [...document.querySelectorAll<HTMLElement>('.xterm-rows > div')]
        return rows.some((row) => (row.textContent ?? '').trim() === sentinel)
      },
      { timeout: WAIT_MS },
      SENTINEL,
    )
    console.log(`[terminal] 键入「echo ${SENTINEL}」回车，xterm 里出现输出行「${SENTINEL}」`)
    console.log(`[terminal] 截图  ${await w.shot('terminal')}`)

    // ─── 3. 关标签 → 主进程终端数归零 ─────────────────────────────
    const countOf = (): Promise<number> =>
      w.page.evaluate(async () => {
        const bridge = (window as unknown as { wem?: { terminal?: { debugCount(): Promise<number> } } }).wem
        if (bridge?.terminal === undefined) throw new Error('没有 preload 终端桥')
        return bridge.terminal.debugCount()
      })
    assert.equal(await countOf(), 1, '开着一个终端时主进程应只有它')

    await w.page.evaluate(() => {
      const close = document.querySelector<HTMLButtonElement>(
        '[role="tab"][aria-selected="true"] button[title="关闭标签"]',
      )
      if (close === null) throw new Error('激活标签上没有关闭钮')
      close.click()
    })
    await w.page.waitForFunction(
      () => document.querySelector('.xterm') === null && document.querySelector('[role="tab"]') === null,
      { timeout: WAIT_MS },
    )
    await w.page.waitForFunction(
      async () => {
        const bridge = (window as unknown as { wem?: { terminal?: { debugCount(): Promise<number> } } }).wem
        if (bridge?.terminal === undefined) return false
        return (await bridge.terminal.debugCount()) === 0
      },
      { timeout: WAIT_MS },
    )
    console.log('[terminal] 关标签后主进程终端数归零（debugCount = 0）')

    // ─── 4. 再开一个然后整页重载：旧页的终端也收掉 ────────────────
    await w.page.evaluate((selector) => {
      document.querySelector<HTMLButtonElement>(selector)?.click()
    }, TERMINAL_BUTTON)
    await w.page.waitForFunction(() => document.querySelector('.xterm') !== null, { timeout: WAIT_MS })
    await w.page.waitForFunction(
      async () => {
        const bridge = (window as unknown as { wem?: { terminal?: { debugCount(): Promise<number> } } }).wem
        return (await (bridge?.terminal?.debugCount() ?? Promise.resolve(-1))) === 1
      },
      { timeout: WAIT_MS },
    )
    await reloadPage(w.page)
    await w.page.waitForFunction(
      async () => {
        const bridge = (window as unknown as { wem?: { terminal?: { debugCount(): Promise<number> } } }).wem
        if (bridge?.terminal === undefined) return false
        return (await bridge.terminal.debugCount()) === 0
      },
      { timeout: WAIT_MS },
    )
    console.log('[terminal] 整页重载后主进程终端数归零（did-start-navigation 收掉旧页的终端）')
  },
  { renderer: 'prod', app: 'electron' },
)

console.log(`\n终端标签场景通过（Electron 真机），总用时 ${Math.round(performance.now() - t0)} ms`)