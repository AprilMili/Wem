/**
 * 对话与外壳的自测夹具：把会话状态直接灌进 agentStore 的分片（只有 dev 渲染进程能 import 源码模块），
 * 于是长对话、审批、提问这些「只有模型真的跑起来才会出现」的画面在浏览器沙箱里可复现。
 *
 * 浏览器沙箱没有 preload：个人空间与工作台文件夹走 folderStore 的 localStorage（wem-folders），
 * 写它之后重载页面即生效。
 */
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import type { Wem } from './harness.ts'

export interface FixtureEntry {
  kind: 'user' | 'assistant' | 'tool' | 'notice' | 'error'
  id: string
  [field: string]: unknown
}

export interface Fixture {
  entries: FixtureEntry[]
  pendingApproval?: { approvalId: string; toolName: string; message: string } | null
  pendingQuestions?: unknown[]
  streaming?: boolean
  activity?: string | null
  lastNotice?: string | null
  usage?: { used: number; max: number } | null
  tasks?: unknown[]
}

/** 把个人空间与工作台都指到沙箱文件夹（可选指定主题），重载页面让它生效 */
export async function prepareFolders(w: Wem, theme: 'light' | 'dark' = 'light'): Promise<void> {
  await w.page.evaluate(
    (dir: string, mode: string) => {
      localStorage.setItem(
        'wem-folders',
        JSON.stringify({ state: { personalDir: dir, dir, recent: [dir] }, version: 0 }),
      )
      localStorage.setItem('wem-theme', mode)
    },
    w.workspaceDir,
    theme,
  )
  await w.page.reload({ waitUntil: 'load' })
  await w.page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await sleep(600)
}

/** 空窗格里点「新建对话」，拿到新标签的 id（分片键） */
export async function openBlankChat(page: Page): Promise<string> {
  await page.evaluate(() => {
    const hit = Array.from(document.querySelectorAll('button')).find((b) =>
      (b.textContent ?? '').includes('新建对话'),
    )
    if (hit === undefined) throw new Error('窗格里没有「新建对话」按钮')
    hit.click()
  })
  await page.waitForFunction(() => document.querySelector('.chat-entries') !== null)
  return await activeTabId(page)
}

/** 焦点窗格激活标签的 id（页面侧取，走动态 import 的 store） */
export async function activeTabId(page: Page): Promise<string> {
  return await page.evaluate(async (specifier: string) => {
    // 页内按运行时字符串 import 源码模块（只有 vite dev 服务解得了）：类型由这里断言
    const mod = (await import(/* @vite-ignore */ specifier)) as {
      useWindowStore: { getState(): { panes: { nodes: Record<string, { tabs?: string[]; activeTabId?: string | null }>; activePaneId: string } } }
    }
    const panes = mod.useWindowStore.getState().panes
    const pane = panes.nodes[panes.activePaneId]
    if (pane === undefined || pane.tabs === undefined) throw new Error('焦点窗格不是叶子')
    const id = pane.activeTabId
    if (id === null || id === undefined) throw new Error('焦点窗格没有激活标签')
    return id
  }, '/src/layout/windowStore.ts')
}

/** 把一份会话内容灌进指定分片（分片键 = 标签 id）；组件下一次渲染就画出来 */
export async function injectFixture(page: Page, tabKey: string, fixture: Fixture): Promise<void> {
  await page.evaluate(
    async (specifier: string, key: string, data: Fixture) => {
      const mod = (await import(/* @vite-ignore */ specifier)) as {
        useAgentStore: {
          getState(): { chats: Record<string, { ctx: Record<string, unknown>; tasks: unknown[] }> }
          setState(partial: unknown): void
        }
      }
      const state = mod.useAgentStore.getState()
      const shard = state.chats[key]
      if (shard === undefined) throw new Error(`没有分片 ${key}`)
      mod.useAgentStore.setState({
        chats: {
          ...state.chats,
          [key]: {
            ...shard,
            tasks: data.tasks ?? [],
            ctx: {
              ...shard.ctx,
              entries: data.entries,
              streaming: data.streaming ?? false,
              activity: data.activity ?? null,
              pendingApproval: data.pendingApproval ?? null,
              pendingQuestions: data.pendingQuestions ?? [],
              lastNotice: data.lastNotice ?? null,
              usage: data.usage ?? null,
            },
          },
        },
      })
    },
    '/src/stores/agentStore.ts',
    tabKey,
    fixture,
  )
  await sleep(250)
}

/** 打开第二个对话标签（同一窗格），返回它的标签 id */
export async function openChatTab(page: Page): Promise<string> {
  await page.evaluate(async (specifier: string) => {
    const chat = (await import(/* @vite-ignore */ specifier)) as { newChatInCurrentFolder(): void }
    chat.newChatInCurrentFolder()
  }, '/src/lib/newChat.ts')
  await sleep(300)
  return await activeTabId(page)
}

/** 把焦点窗格横着拆成两块：新窗格拿当前标签，原窗格留空 */
export async function splitActivePane(page: Page): Promise<void> {
  await page.evaluate(async (specifier: string) => {
    const mod = (await import(/* @vite-ignore */ specifier)) as {
      useWindowStore: {
        getState(): {
          panes: { nodes: Record<string, { tabs?: string[]; activeTabId?: string | null }>; activePaneId: string }
          splitPane(paneId: string, direction: 'row' | 'column', tabId: string, placement: 'before' | 'after'): void
        }
      }
    }
    const store = mod.useWindowStore.getState()
    const pane = store.panes.nodes[store.panes.activePaneId]
    const tabId = pane?.activeTabId
    if (tabId === null || tabId === undefined) throw new Error('没有可拆的标签')
    store.splitPane(store.panes.activePaneId, 'row', tabId, 'after')
  }, '/src/layout/windowStore.ts')
  await sleep(350)
}

/** 一段够长的对话：用户/助手/工具卡（含 diff）/提示/错误轮着来，共 count 个条目 */
export function longConversation(count: number): Fixture {
  const entries: FixtureEntry[] = []
  const para =
    '这一条是助手正文，用来量对话区一行能放多少个汉字、滚动与重排要多久；段落里的字都不重复地换着写，避免整行同字影响字号测量。'
  for (let i = 0; entries.length < count; i++) {
    entries.push({
      kind: 'user',
      id: `u${i}`,
      blocks: [{ kind: 'text', text: `第 ${i + 1} 轮：把这段对话往下接着说，越自然越好。` }],
    })
    if (entries.length >= count) break
    entries.push({
      kind: 'assistant',
      id: `a${i}`,
      thinkingOpen: false,
      blocks: [
        { kind: 'thinking', text: '先看要改哪几个文件，再看有没有别处引用它。' },
        { kind: 'text', text: para },
        { kind: 'text', text: `第 ${i + 1} 段补充说明：${para}` },
      ],
    })
    if (entries.length >= count) break
    entries.push({
      kind: 'tool',
      id: `t${i}`,
      name: i % 3 === 0 ? 'apply_patch' : 'shell_exec',
      argsSummary: i % 3 === 0 ? 'path: src/renderer/src/components/shell/PaneView.tsx' : 'command: git status --short',
      argsJson: JSON.stringify({ command: 'git status --short', cwd: 'L:/CCSpace/Wem' }, null, 2),
      status: 'done',
      result: [
        {
          kind: 'text',
          text:
            i % 3 === 0
              ? '@@ -12,7 +12,7 @@\n-  const a = 1\n+  const a = 2'
              : ' M src/renderer/src/components/shell/PaneView.tsx\n?? e2e/chatAudit.ts',
        },
      ],
      artifact: null,
    })
  }
  return { entries }
}

/** 画面最满的一屏：工具卡（含展开的 diff）、审批、提问、进行时状态行一起出现 */
export function busyConversation(): Fixture {
  const para =
    '落定的助手正文用块树画：这里的字号、行距与流式那一段应该一致，不然一落定就跳一行。'
  const entries: FixtureEntry[] = [
    { kind: 'user', id: 'bu1', blocks: [{ kind: 'text', text: '帮我看看 PaneView 的拖放落点，顺手把字号对一下。' }] },
    {
      kind: 'assistant',
      id: 'ba1',
      thinkingOpen: true,
      blocks: [
        { kind: 'thinking', text: '先读一遍 PaneView，再看 ChatView 的字号定义。' },
        { kind: 'text', text: para },
      ],
    },
    {
      kind: 'tool',
      id: 'bt1',
      name: 'shell_exec',
      argsSummary: 'command: git status --short',
      argsJson: JSON.stringify({ command: 'git status --short', cwd: 'L:/CCSpace/Wem' }, null, 2),
      status: 'done',
      result: [{ kind: 'text', text: ' M src/renderer/src/components/shell/PaneView.tsx\n?? e2e/chatAudit.ts' }],
      artifact: null,
      open: false,
    },
    {
      kind: 'tool',
      id: 'bt2',
      name: 'apply_patch',
      argsSummary: 'path: src/renderer/src/components/shell/PaneView.tsx',
      argsJson: JSON.stringify({ path: 'src/renderer/src/components/shell/PaneView.tsx' }, null, 2),
      status: 'done',
      result: [
        {
          kind: 'text',
          text: '@@ -134,7 +134,7 @@\n-  const target = targetFor(event)\n+  const target = targetFor(event)\n-  if (target === null) setDropTarget(null)\n+  if (target === null) setDropTarget((prev) => (prev === null ? prev : null))',
        },
      ],
      artifact: null,
      open: true,
    },
    { kind: 'notice', id: 'bn1', text: 'ℹ 后台任务 bash#12 已完成（退出码 0）' },
    { kind: 'error', id: 'be1', message: '这一轮没有可用模型：先在 [agent].endpoints 里给端点声明模型。' },
  ]
  return {
    entries,
    usage: { used: 62_000, max: 200_000 },
    lastNotice: null,
    pendingApproval: {
      approvalId: 'ap1',
      toolName: 'shell_exec',
      message: '要在这个文件夹里执行：rm -rf target/tmp（权限规则里的 ask 档）',
    },
    pendingQuestions: [
      {
        id: 'scope',
        header: '范围',
        question: '这次要动的范围是哪个？',
        detail: '选错也不会立刻改文件，提交前还能撤回。',
        options: [
          { label: '只改外壳', description: '标题栏、侧边栏、窗口区' },
          { label: '只改对话', description: 'ChatView 与它的子组件' },
        ],
        multi_select: false,
      },
    ],
  }
}
