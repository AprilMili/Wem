/**
 * 关标签（node --test 跑，假 preload 桥）
 *
 * 钉住：关终端标签会通知主进程收掉那个终端（kill + 等退出），不只是把标签从布局里摘掉；
 * 关普通标签不碰终端。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import '../../../test/storeHarness.ts'
import type { TerminalBridge } from '@/api/terminal.ts'

const { closeTabWithConfirm } = await import('@/components/shell/closeTab.ts')
const { useWindowStore } = await import('@/layout/windowStore.ts')
const { terminalApi } = await import('@/api/terminal.ts')

function installBridge(): { closed: string[]; outputListeners: Set<unknown> } {
  const closed: string[] = []
  const outputListeners = new Set<unknown>()
  let next = 0
  const terminal: TerminalBridge = {
    create: async () => `pty-${++next}`,
    write: async () => {},
    resize: async () => {},
    close: async (id) => {
      closed.push(id)
    },
    onOutput: (handler) => {
      outputListeners.add(handler)
      return () => {
        outputListeners.delete(handler)
      }
    },
    onExited: () => () => {},
    debugCount: async () => 0,
  }
  const window = (globalThis as unknown as { window: Record<string, unknown> }).window
  window['wem'] = {
    terminal,
    layout: { read: async () => null, write: async () => {} },
  }
  return { closed, outputListeners }
}

test('关终端标签：标签从布局里去掉，同时通知主进程关掉这个终端', async () => {
  const fake = installBridge()
  const session = await terminalApi().open({ cols: 80, rows: 24 })
  const tab = { id: `terminal:${session.id}`, kind: 'terminal' as const, title: '终端', terminalId: session.id }
  const windowStore = useWindowStore.getState()
  windowStore.openTab(tab)
  assert.ok(useWindowStore.getState().panes.tabs[tab.id] !== undefined)

  closeTabWithConfirm(tab)
  assert.equal(useWindowStore.getState().panes.tabs[tab.id], undefined, '标签从布局里摘掉')
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.deepEqual(fake.closed, ['pty-1'], '主进程收到 close')
  assert.equal(fake.outputListeners.size, 0, '会话退掉了桥上的输出订阅')
})

test('关普通标签：不触碰终端', async () => {
  const fake = installBridge()
  const tab = { id: 'note-1', kind: 'note' as const, title: '笔记显示名', documentId: 'd1' }
  const windowStore = useWindowStore.getState()
  windowStore.openTab(tab)
  closeTabWithConfirm(tab)
  assert.equal(useWindowStore.getState().panes.tabs['note-1'], undefined)
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.deepEqual(fake.closed, [])
})