/**
 * 对话与外壳的性能读数：node e2e/chatPerf.ts [tag]
 *
 * 量的是「要不要虚拟化」这几个数字（dev 渲染进程：只有它能把 1000 条灌进分片，见 chatFixtures）：
 *   1. 侧栏 300 条会话的渲染与视图切换；
 *   2. 1000 条目对话的首次渲染（灌进分片 → 两帧画出来）；
 *   3. 1000 条目对话的滚动帧间隔（每帧 200px 往下滚）；
 *   4. 流式增量：再吐 30 个 token，在 1000 条目与 10 条目两种会话里各量一次
 *      （流式期间整份列表要不要重画，看两个数差多少）；
 *   5. 切会话：1000 条目的会话 ↔ 10 条目的会话（挂载 / 卸下一整列）；
 *   6. 拖标签时每次 dragover 的代价（1000 条目的窗格上）；
 *   7. 30 个标签的标签栏；
 *   8. 试装 content-visibility 后同样的切会话与滚动（决定要不要落这条 CSS）。
 *
 * 浏览器是 headless Edge（软件光栅）；dev 下 React 是开发版（有 owner stack 开销），
 * 绝对值比生产构建大，同环境横比才有意义。
 */
import { writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { longConversation, openBlankChat, openChatTab, prepareFolders } from './chatFixtures.ts'

const TAG = process.argv[2] ?? 'run'
const LONG_COUNT = 1000
const SESSION_COUNT = 300
const TAB_COUNT = 30
const STREAM_DELTAS = 30
const CV_STYLE = '.chat-entries > * { content-visibility: auto; contain-intrinsic-size: auto 120px; }'

// ─── 页面侧探针（只读 DOM 与 rAF，不含模块 import）────────────────

/** 每帧 200px 往下滚到底：帧间隔统计 */
async function scrollProbe(): Promise<unknown> {
  const scroller = document.querySelector('.chat-entries')?.parentElement as HTMLElement | null
  if (scroller === null) throw new Error('没有消息滚动容器')
  scroller.scrollTop = 0
  await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
  const deltas: number[] = []
  let last = performance.now()
  await new Promise<void>((resolve) => {
    const step = (now: number): void => {
      deltas.push(now - last)
      last = now
      scroller.scrollTop += 200
      if (scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1 || deltas.length > 1200) {
        resolve()
        return
      }
      requestAnimationFrame(step)
    }
    requestAnimationFrame(step)
  })
  deltas.shift()
  const sorted = [...deltas].sort((a, b) => a - b)
  const at = (q: number): number => Math.round((sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * q))] ?? 0) * 10) / 10
  return {
    frames: deltas.length,
    avg: deltas.length === 0 ? null : Math.round((deltas.reduce((a, b) => a + b, 0) / deltas.length) * 10) / 10,
    p95: at(0.95),
    max: at(1),
    over50ms: deltas.filter((dt) => dt > 50).length,
    scrollHeight: scroller.scrollHeight,
  }
}

/** 两张标签之间来回点 4 次：点到挂上（两帧）算一次 */
async function switchProbe(longId: string, shortId: string): Promise<Array<{ to: string; ms: number }>> {
  const frame = (): Promise<void> => new Promise((resolve) => requestAnimationFrame(() => resolve()))
  const click = (id: string): void => {
    document.querySelector<HTMLElement>(`[data-tab-id="${CSS.escape(id)}"]`)?.click()
  }
  const runs: Array<{ to: string; ms: number }> = []
  for (let i = 0; i < 4; i++) {
    const toShort = i % 2 === 0
    const start = performance.now()
    click(toShort ? shortId : longId)
    await frame()
    await frame()
    runs.push({ to: toShort ? '10 条目' : '1000 条目', ms: Math.round(performance.now() - start) })
  }
  return runs
}

await withWem(async (w) => {
  const page: Page = w.page
  const report: Record<string, unknown> = {}

  await prepareFolders(w, 'light')

  // ─── 1. 侧栏 300 条会话 ───
  // daemon 只列「有消息」的会话：每条都要 create + 发一句（模型没配，跑一步就报错，消息照样记下）
  const createStart = performance.now()
  for (let i = 0; i < SESSION_COUNT; i++) {
    const created = await w.rpc<{ session_id: string }>('sessions.create', { folder: w.workspaceDir })
    try {
      await w.rpc('session.send', { session_id: created.session_id, message: `压测会话 ${i}` })
    } catch {
      // 没配模型时 send 会报错，但用户那条消息已经记进会话，列表照样列出来
    }
  }
  const buildMs = Math.round(performance.now() - createStart)
  await page.reload({ waitUntil: 'load' })
  await page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  const rowsWatch = page.waitForFunction(
    (want) => (document.querySelectorAll('ul > li > button').length >= want ? performance.now() : false),
    { timeout: 60_000 },
    SESSION_COUNT,
  )
  const rowsAt = Math.round(await rowsWatch.then((handle) => handle.jsonValue() as Promise<number>))
  report['sidebarList'] = await page.evaluate(
    async (windowModule: string, reloadedAt: number) => {
      const windowMod = (await import(/* @vite-ignore */ windowModule)) as unknown as {
        useWindowStore: { getState(): { setSidebarView(view: 'files' | 'sessions' | 'personal'): void } }
      }
      const frame = (): Promise<void> => new Promise((resolve) => requestAnimationFrame(() => resolve()))
      const runs: number[] = []
      for (let i = 0; i < 5; i++) {
        windowMod.useWindowStore.getState().setSidebarView('files')
        await frame()
        const t = performance.now()
        windowMod.useWindowStore.getState().setSidebarView('sessions')
        await frame()
        await frame()
        runs.push(Math.round((performance.now() - t) * 10) / 10)
      }
      windowMod.useWindowStore.getState().setSidebarView('personal')
      await frame()
      return {
        rows: document.querySelectorAll('ul > li > button').length,
        rowsAtMs: Math.round(reloadedAt),
        switchMs: runs,
      }
    },
    '/src/layout/windowStore.ts',
    rowsAt,
  )
  report['sidebarList'] = { buildMs: buildMs, ...(report['sidebarList'] as object) }
  console.log(`侧栏   ${SESSION_COUNT} 条会话：${JSON.stringify(report['sidebarList'])}`)
  await sleep(200)

  // ─── 2-4. 1000 条目对话：首次渲染、滚动、流式 ───
  const longTab = await openBlankChat(page)
  report['firstRender'] = await page.evaluate(
    async (specifier: string, fixture: unknown, tabKey: string) => {
      const agent = (await import(/* @vite-ignore */ specifier)) as unknown as {
        useAgentStore: {
          getState(): { chats: Record<string, { ctx: Record<string, unknown> }> }
          setState(partial: unknown): void
        }
      }
      const frame = (): Promise<void> => new Promise((resolve) => requestAnimationFrame(() => resolve()))
      const state = agent.useAgentStore.getState()
      const shard = state.chats[tabKey]
      if (shard === undefined) throw new Error(`没有分片 ${tabKey}`)
      const start = performance.now()
      agent.useAgentStore.setState({
        chats: {
          ...state.chats,
          [tabKey]: { ...shard, ctx: { ...shard.ctx, sessionId: 's1', entries: (fixture as { entries: unknown[] }).entries } },
        },
      })
      await frame()
      await frame()
      return { ms: Math.round(performance.now() - start), entries: (fixture as { entries: unknown[] }).entries.length }
    },
    '/src/stores/agentStore.ts',
    longConversation(LONG_COUNT),
    longTab,
  )
  console.log(`首屏   ${LONG_COUNT} 条目灌进分片到画出来：${JSON.stringify(report['firstRender'])}`)
  await sleep(500)

  report['scroll'] = await page.evaluate(scrollProbe)
  console.log(`滚动   1000 条目每帧 200px：${JSON.stringify(report['scroll'])}`)

  // 流式增量：先 1000 条目的会话，再 10 条目的会话（两个数的差 = 整份列表跟着重画）
  const streamCost = async (sessionId: string): Promise<{ avg: number; max: number; deltas: number }> => {
    return await page.evaluate(
      async (specifier: string, chatModule: string, session: string, count: number) => {
        const agent = (await import(/* @vite-ignore */ specifier)) as unknown as {
          useAgentStore: { getState(): unknown; setState(partial: unknown): void }
        }
        const chat = (await import(/* @vite-ignore */ chatModule)) as unknown as {
          applyShardEvent(chats: unknown, incoming: unknown): unknown
        }
        const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0))
        const times: number[] = []
        for (let i = 0; i < count; i++) {
          const state = agent.useAgentStore.getState() as { chats: unknown }
          const start = performance.now()
          agent.useAgentStore.setState({
            chats: chat.applyShardEvent(state.chats, {
              session_id: session,
              agent_id: 'main',
              event: { type: 'text_delta', text: '字' },
            }),
          })
          await tick()
          times.push(performance.now() - start)
        }
        times.shift()
        return {
          deltas: times.length,
          avg: Math.round((times.reduce((a, b) => a + b, 0) / times.length) * 100) / 100,
          max: Math.round(Math.max(...times) * 100) / 100,
        }
      },
      '/src/stores/agentStore.ts',
      '/src/stores/chat/index.ts',
      sessionId,
      STREAM_DELTAS,
    )
  }
  report['streamLong'] = await streamCost('s1')
  console.log(`流式   1000 条目里再吐 ${STREAM_DELTAS} 个 token：${JSON.stringify(report['streamLong'])} ms/个`)

  // ─── 5. 短会话（10 条目）与切会话 ───
  const shortTab = await openChatTab(page)
  await page.evaluate(
    async (specifier: string, tabKey: string, fixture: unknown) => {
      const agent = (await import(/* @vite-ignore */ specifier)) as unknown as {
        useAgentStore: {
          getState(): { chats: Record<string, { ctx: Record<string, unknown> }> }
          setState(partial: unknown): void
        }
      }
      const state = agent.useAgentStore.getState()
      const shard = state.chats[tabKey]
      if (shard === undefined) throw new Error(`没有分片 ${tabKey}`)
      agent.useAgentStore.setState({
        chats: {
          ...state.chats,
          [tabKey]: { ...shard, ctx: { ...shard.ctx, sessionId: 's2', entries: (fixture as { entries: unknown[] }).entries } },
        },
      })
    },
    '/src/stores/agentStore.ts',
    shortTab,
    longConversation(10),
  )
  await sleep(300)
  report['streamShort'] = await streamCost('s2')
  console.log(`流式   10 条目里再吐 ${STREAM_DELTAS} 个 token：${JSON.stringify(report['streamShort'])} ms/个`)

  report['switchTab'] = await page.evaluate(switchProbe, longTab, shortTab)
  console.log(`切标签 ${JSON.stringify(report['switchTab'])}`)

  // ─── 6. 拖标签时每次 dragover 的代价（窗格里有 1000 条目的对话）───
  await page.evaluate((tabId: string) => {
    document.querySelector<HTMLElement>(`[data-tab-id="${CSS.escape(tabId)}"]`)?.click()
  }, longTab)
  await sleep(400)
  report['dragover'] = await page.evaluate(
    async (specifier: string) => {
      const windowMod = (await import(/* @vite-ignore */ specifier)) as unknown as {
        useWindowStore: { getState(): { setDraggingTab(id: string | null): void } }
      }
      const paneEl = Array.from(document.querySelectorAll<HTMLElement>('[data-pane-id]')).at(-1)
      if (paneEl === undefined) throw new Error('没有窗格')
      const rect = paneEl.getBoundingClientRect()
      const dataTransfer = new DataTransfer()
      const dragging = 'chat:foreign-tab'
      dataTransfer.setData('application/x-wem-tab', dragging)
      const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0))
      // 拖的是一个不在这个窗格里的标签：落在窗格中间是合法落点（不是自己窗格，也不是边缘）
      windowMod.useWindowStore.getState().setDraggingTab(dragging)
      await tick()
      const times: number[] = []
      for (let i = 0; i < 20; i++) {
        const x = rect.x + rect.width * (0.45 + (i % 5) * 0.015)
        const y = rect.y + rect.height * 0.6
        const start = performance.now()
        paneEl.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer }))
        await tick()
        times.push(performance.now() - start)
      }
      windowMod.useWindowStore.getState().setDraggingTab(null)
      await tick()
      times.shift()
      return {
        events: times.length,
        avg: Math.round((times.reduce((a, b) => a + b, 0) / times.length) * 100) / 100,
        max: Math.round(Math.max(...times) * 100) / 100,
        entriesInPane: document.querySelectorAll('.chat-entries > *').length,
      }
    },
    '/src/layout/windowStore.ts',
  )
  console.log(`拖标签 dragover（窗格里 ${(report['dragover'] as { entriesInPane: number }).entriesInPane} 个条目）：${JSON.stringify(report['dragover'])} ms/次`)

  // ─── 7. 30 个标签的标签栏 ───
  report['tabs'] = await page.evaluate(
    async (specifier: string, count: number) => {
      const windowMod = (await import(/* @vite-ignore */ specifier)) as unknown as {
        useWindowStore: { getState(): { openTab(tab: { id: string; kind: 'chat'; title: string }): void } }
      }
      const frame = (): Promise<void> => new Promise((resolve) => requestAnimationFrame(() => resolve()))
      const start = performance.now()
      for (let i = 0; i < count; i++) {
        windowMod.useWindowStore.getState().openTab({ id: `chat:perf-${i}`, kind: 'chat', title: `压测会话 ${i}` })
      }
      await frame()
      await frame()
      const openMs = performance.now() - start
      const switchStart = performance.now()
      windowMod.useWindowStore.getState().openTab({ id: 'chat:perf-0', kind: 'chat', title: '压测会话 0' })
      await frame()
      await frame()
      const strip = document.querySelector('[role="tablist"]')
      return {
        openedMs: Math.round(openMs),
        switchMs: Math.round(performance.now() - switchStart),
        tabsInStrip: document.querySelectorAll('[role="tab"]').length,
        stripScrollWidth: strip?.scrollWidth ?? null,
        stripClientWidth: strip?.clientWidth ?? null,
      }
    },
    '/src/layout/windowStore.ts',
    TAB_COUNT,
  )
  console.log(`标签栏 ${TAB_COUNT} 个标签：${JSON.stringify(report['tabs'])}`)

  // ─── 8. 试装 content-visibility：同一段 1000 条目再量一遍 ───
  await page.addStyleTag({ content: CV_STYLE })
  await sleep(300)
  report['switchTabCv'] = await page.evaluate(switchProbe, longTab, shortTab)
  console.log(`切标签（装 content-visibility 后）${JSON.stringify(report['switchTabCv'])}`)
  report['scrollCv'] = await page.evaluate(scrollProbe)
  console.log(`滚动（装 content-visibility 后）${JSON.stringify(report['scrollCv'])}`)

  const file = path.join(import.meta.dirname, 'shots', `chat-perf-${TAG}.json`)
  await writeFile(file, JSON.stringify(report, null, 2))
  console.log(`\n读数写到 ${file}`)
})
