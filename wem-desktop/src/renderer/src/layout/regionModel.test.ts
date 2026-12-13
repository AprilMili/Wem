/**
 * 分区布局模型的规则（node --test 跑，纯数据不碰 DOM）
 *
 * 这是「整个应用最多四个区」的唯一出处：拆分方向、上限、合并塌缩、标签唯一、
 * 序列化往返、坏数据退回默认，全部钉在这里。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  CHAT_TAB,
  FILES_TAB,
  MAX_PANES,
  closeTab,
  closeTabsOfWorkspace,
  defaultLayout,
  deserializeLayout,
  findPane,
  findTabPane,
  focusTab,
  leafCount,
  moveTab,
  openTab,
  panesOf,
  resizeSplit,
  retitleTab,
  serializeLayout,
  splitPane,
} from './regionModel.ts'
import type { LayoutNode, LayoutTab, SplitNode } from './regionModel.ts'

function paneIds(layout: LayoutNode): string[] {
  return panesOf(layout).map((pane) => pane.id)
}

function splitOf(layout: LayoutNode): SplitNode {
  assert.equal(layout.type, 'split')
  return layout as SplitNode
}

function sizeSum(layout: LayoutNode): number {
  if (layout.type === 'pane') return 100
  return Math.round(layout.sizes.reduce((sum, size) => sum + size, 0))
}

function assertHealthy(layout: LayoutNode): void {
  const panes = panesOf(layout)
  assert.ok(panes.length >= 1 && panes.length <= MAX_PANES, `区数 ${panes.length}`)
  const ids = panes.flatMap((pane) => pane.tabs.map((tab) => tab.id))
  assert.equal(new Set(ids).size, ids.length, '同一标签不能出现在两个区')
  for (const pane of panes) {
    if (pane.activeTabId !== null) {
      assert.ok(pane.tabs.some((tab) => tab.id === pane.activeTabId))
    }
    if (pane.tabs.length === 0) assert.equal(pane.activeTabId, null)
  }
  if (layout.type === 'split') assert.equal(sizeSum(layout), 100)
}

test('默认布局：左右两个区，左边会话、右边文件', () => {
  const layout = defaultLayout()
  const root = splitOf(layout)
  assert.equal(root.direction, 'row')
  assert.equal(panesOf(layout).length, 2)
  assert.deepEqual(panesOf(layout)[0].tabs, [CHAT_TAB])
  assert.deepEqual(panesOf(layout)[1].tabs, [FILES_TAB])
  assertHealthy(layout)
})

test('拆分方向：row 并进同一层，column 在那一格里再切一刀', () => {
  const base = defaultLayout()
  // 左右已经是 row：再横向拆一次，并进同一层
  const rowSplit = splitPane(base, 'p1', 'row')
  const rowRoot = splitOf(rowSplit)
  assert.equal(rowRoot.direction, 'row')
  assert.equal(rowRoot.children.length, 3)

  // 纵向拆：p1 那一格变成 column split
  const colSplit = splitPane(base, 'p1', 'column')
  const colRoot = splitOf(colSplit)
  assert.equal(colRoot.children.length, 2)
  const first = colRoot.children[0]
  assert.equal(first.type, 'split')
  assert.equal((first as SplitNode).direction, 'column')
  assert.equal(leafCount(colSplit), 3)
  assert.equal(sizeSum(colSplit), 100)
  assertHealthy(colSplit)
})

test('上限四个：已经四区时再拆不动', () => {
  let layout: LayoutNode = defaultLayout()
  layout = splitPane(layout, 'p1', 'column')
  layout = splitPane(layout, 'p3', 'row')
  assert.equal(leafCount(layout), MAX_PANES)
  const before = serializeLayout(layout)
  const after = splitPane(layout, paneIds(layout)[0], 'row')
  assert.equal(serializeLayout(after), before)
})

test('拖到边缘拆区：标签跟着搬进新区', () => {
  const layout = splitPane(defaultLayout(), 'p1', 'column', CHAT_TAB.id)
  const moved = findTabPane(layout, CHAT_TAB.id)
  assert.ok(moved !== null)
  assert.notEqual(moved?.id, 'p1')
  // 源区被搬空，按「拖走最后一个标签即塌缩」折掉，所以总数仍是 2
  assert.equal(leafCount(layout), 2)
  assertHealthy(layout)
})

test('拖回已有区：合并过去，源区塌缩', () => {
  const layout = splitPane(defaultLayout(), 'p1', 'column', CHAT_TAB.id)
  const merged = moveTab(layout, CHAT_TAB.id, 'p2')
  assert.equal(leafCount(merged), 1)
  assert.deepEqual(
    findPane(merged, 'p2')?.tabs.map((tab) => tab.id),
    [FILES_TAB.id, CHAT_TAB.id],
  )
  assert.equal(findPane(merged, 'p2')?.activeTabId, CHAT_TAB.id)
  assertHealthy(merged)
})

test('区内搬动只是重排', () => {
  const withTwo = openTab(defaultLayout(), { id: 'doc-a', kind: 'note', title: 'A' }, 'p1')
  const reordered = moveTab(withTwo, CHAT_TAB.id, 'p1', 1)
  assert.deepEqual(
    findPane(reordered, 'p1')?.tabs.map((tab) => tab.id),
    ['doc-a', CHAT_TAB.id],
  )
  assert.equal(leafCount(reordered), 2)
  assertHealthy(reordered)
})

test('关掉某区最后一个标签：区塌缩；只剩一个区时留空区', () => {
  const twoPanes = splitPane(defaultLayout(), 'p1', 'column')
  const closed = closeTab(twoPanes, FILES_TAB.id)
  // p2 只有 files 一个标签，关掉后 p2 消失
  assert.equal(leafCount(closed), 2)
  assert.equal(findPane(closed, 'p2'), null)

  const single = closeTab(closeTab(defaultLayout(), FILES_TAB.id), CHAT_TAB.id)
  assert.equal(leafCount(single), 1)
  const only = panesOf(single)[0]
  assert.deepEqual(only.tabs, [])
  assert.equal(only.activeTabId, null)
  assertHealthy(single)
})

test('标签全局唯一：重复 openTab 只切过去，不再插一份', () => {
  const layout = openTab(defaultLayout(), { ...CHAT_TAB }, 'p2')
  const chatPanes = panesOf(layout).filter((pane) => pane.tabs.some((tab) => tab.id === CHAT_TAB.id))
  assert.equal(chatPanes.length, 1)
  assert.equal(chatPanes[0].id, 'p1')
  assertHealthy(layout)
})

test('切标签、改标题、按工作空间批量关', () => {
  const tab: LayoutTab = { id: 'doc-1', kind: 'note', title: '旧名', documentId: 'doc-1', workspace: '/w' }
  let layout = openTab(defaultLayout(), tab, 'p1')
  layout = focusTab(layout, 'p1', tab.id)
  assert.equal(findPane(layout, 'p1')?.activeTabId, tab.id)
  layout = retitleTab(layout, tab.id, '新名')
  assert.equal(findPane(layout, 'p1')?.tabs.find((candidate) => candidate.id === tab.id)?.title, '新名')
  layout = closeTabsOfWorkspace(layout, '/w')
  assert.equal(findPane(layout, 'p1')?.tabs.some((candidate) => candidate.id === tab.id), false)
  assertHealthy(layout)
})

test('拖分隔条：比例归一到 100', () => {
  const layout = resizeSplit(defaultLayout(), 's1', [70, 30])
  assert.deepEqual(splitOf(layout).sizes, [70, 30])
  const wild = resizeSplit(defaultLayout(), 's1', [3, 1])
  assert.equal(sizeSum(wild), 100)
})

test('序列化往返：结构、方向、比例、选中项原样回来', () => {
  let layout: LayoutNode = defaultLayout()
  layout = splitPane(layout, 'p2', 'column', FILES_TAB.id)
  layout = openTab(layout, { id: 'doc-1', kind: 'note', title: '笔记', documentId: 'doc-1', workspace: '/w' }, 'p1')
  layout = resizeSplit(layout, 's1', [60, 40])
  const restored = deserializeLayout(serializeLayout(layout))
  assert.deepEqual(restored, layout)
})

test('坏数据不许把界面带崩', () => {
  for (const raw of [null, '', 'not json', '[]', '{"type":"pane"}', '{"type":"split","children":[]}']) {
    const layout = deserializeLayout(raw)
    assert.equal(leafCount(layout), 2, String(raw))
    assertHealthy(layout)
  }
})

test('旧数据里的未知标签、重复标签、超上限区数都被收干净', () => {
  const raw = JSON.stringify({
    type: 'split',
    id: 's1',
    direction: 'row',
    sizes: [50, 50],
    children: [
      {
        type: 'pane',
        pane: {
          id: 'p1',
          tabs: [
            { id: 'chat', kind: 'chat', title: '会话' },
            { id: 'x', kind: 'unknown-kind', title: '怪东西' },
            { id: 'dup', kind: 'files', title: '文件' },
            { id: 'dup', kind: 'sessions', title: '重复' },
          ],
          activeTabId: 'missing',
        },
      },
      { type: 'pane', pane: { id: 'p2', tabs: [{ id: 'terminal', kind: 'terminal', title: '终端' }], activeTabId: 'terminal' } },
    ],
  })
  const layout = deserializeLayout(raw)
  const first = panesOf(layout)[0]
  assert.deepEqual(first.tabs.map((tab) => tab.id), ['chat', 'dup'])
  assert.equal(first.tabs[1].kind, 'files')
  assert.equal(first.activeTabId, 'chat')
  assertHealthy(layout)
})

test('区数超上限的旧数据退回默认布局', () => {
  const raw = JSON.stringify({
    type: 'split',
    id: 's1',
    direction: 'row',
    sizes: [25, 25, 25, 25],
    children: Array.from({ length: 5 }, (_, index) => ({
      type: 'pane',
      pane: { id: `p${index + 1}`, tabs: [], activeTabId: null },
    })),
  })
  const layout = deserializeLayout(raw)
  assert.equal(leafCount(layout), 2)
})
