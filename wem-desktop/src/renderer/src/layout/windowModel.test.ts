import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  MAX_PANES,
  PANE_MIN_SIZE,
  RIGHT_SIDEBAR_DEFAULT_WIDTH,
  RIGHT_SIDEBAR_MAX_WIDTH,
  RIGHT_SIDEBAR_MIN_WIDTH,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_VIEWS,
  WORKBENCH_VIEWS,
  activeTab,
  bindTab,
  canSplit,
  chatTabFor,
  chatTabId,
  closeTab,
  defaultLayout,
  defaultPaneLayout,
  defaultRightSidebar,
  defaultSidebar,
  deserializeLayout,
  focusPane,
  focusTab,
  isPaneNode,
  isSplitNode,
  moveTab,
  normalizeSizes,
  newBlankChatTab,
  openTab,
  paneIds,
  paneOfTab,
  retitleTab,
  resizeSplit,
  serializeLayout,
  setRightSidebarView,
  setRightSidebarWidth,
  setSidebarView,
  setSidebarWidth,
  splitPane,
  toggleRightSidebar,
  toggleSidebar,
  withPaneLayout,
} from './windowModel.ts'
import type { LayoutTab, PaneLayout, PaneNode, SplitNode } from './windowModel.ts'

type Layout = PaneLayout

/** 对话标签（模型只看 kind 与 id，测试里固定用 'chat' 当 id） */
const CHAT_TAB: LayoutTab = { id: 'chat', kind: 'chat', title: '会话' }

const code = (id: string) => ({ id, kind: 'code' as const, title: id, filePath: id })
/** 取一个窗格节点；不是窗格就当场失败，后面才能直接读 tabs / activeTabId */
const pane = (layout: Layout, id: string): PaneNode => {
  const node = layout.nodes[id]
  assert.ok(isPaneNode(node), `节点 ${id} 不是窗格：${JSON.stringify(node)}`)
  return node
}
/** 取一个分割节点；同上 */
const split = (layout: Layout, id: string): SplitNode => {
  const node = layout.nodes[id]
  assert.ok(isSplitNode(node), `节点 ${id} 不是分割节点：${JSON.stringify(node)}`)
  return node
}
const sum = (sizes: number[]) => sizes.reduce((a, b) => a + b, 0)

function assertInvariants(layout: Layout): void {
  const ids = paneIds(layout)
  assert.ok(ids.length >= 1 && ids.length <= MAX_PANES)
  const seen = new Set<string>()
  const walk = (id: string): void => {
    assert.equal(seen.has(id), false, `节点 ${id} 被访问了两次（有环或重复）`)
    seen.add(id)
    const node = layout.nodes[id]
    assert.ok(node !== undefined, `节点 ${id} 不在表里`)
    assert.equal(node.id, id)
    if (isSplitNode(node)) {
      assert.ok(node.children.length >= 2)
      assert.equal(node.sizes.length, node.children.length)
      assert.ok(node.sizes.every((size) => size >= PANE_MIN_SIZE), `sizes ${node.sizes} 有低于下限的`)
      assert.ok(Math.abs(sum(node.sizes) - 1) < 1e-9, `sizes ${node.sizes} 和不是 1`)
      node.children.forEach(walk)
    } else {
      if (id !== layout.rootId) assert.ok(node.tabs.length >= 1, `非根窗格 ${id} 空着`)
      assert.ok(node.activeTabId === null || node.tabs.includes(node.activeTabId))
      for (const tabId of node.tabs) {
        assert.ok(layout.tabs[tabId] !== undefined, `窗格 ${id} 引用了不在表里的标签 ${tabId}`)
        assert.equal(paneOfTab(layout, tabId), id, `标签 ${tabId} 出现在两个窗格里`)
      }
    }
  }
  walk(layout.rootId)
  assert.equal(seen.size, Object.keys(layout.nodes).length, '表里有走不到的节点')
  assert.ok(ids.includes(layout.activePaneId))
  for (const tabId of Object.keys(layout.tabs)) assert.ok(paneOfTab(layout, tabId) !== null, `标签 ${tabId} 没进任何窗格`)
}

test('默认：一块空窗格、焦点在它；右侧边栏收着、侧边栏在个人空间', () => {
  const layout = defaultLayout()
  assert.deepEqual(layout.pane, defaultPaneLayout())
  assert.deepEqual(layout.right, defaultRightSidebar())
  assert.deepEqual(layout.sidebar, { view: 'personal', collapsed: false, width: SIDEBAR_DEFAULT_WIDTH })
  assert.equal(layout.rightSidebarWidth, RIGHT_SIDEBAR_DEFAULT_WIDTH)
  assert.deepEqual(paneIds(defaultPaneLayout()), ['pane-1'])
  assert.equal(canSplit(defaultPaneLayout()), true)
})

test('侧边栏视图：个人空间一个（对话），工作台两个（文件、对话），没有别的', () => {
  assert.deepEqual(SIDEBAR_VIEWS, ['personal', 'files', 'sessions'])
  assert.deepEqual(WORKBENCH_VIEWS, ['files', 'sessions'])
})

test('开标签：新标签进焦点窗格并激活；已经在别的窗格里就切过去（焦点窗格跟着换）', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  assert.deepEqual(pane(layout, 'pane-1').tabs, ['chat', 'a.ts'])
  assert.equal(pane(layout, 'pane-1').activeTabId, 'a.ts')
  layout = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  assert.equal(paneOfTab(layout, 'a.ts'), 'pane-2')
  const again = openTab(layout, { ...CHAT_TAB, title: 'ignored' })
  assert.equal(again.activePaneId, 'pane-1', '已存在的标签在 pane-1，焦点窗格跟着切过去')
  assert.equal(again.tabs.chat.title, '会话', '已存在的标签原样，不被新传的覆盖')
  assertInvariants(again)
})

test('拆窗格：新窗格在指定方向、标签搬进去并成为焦点；原来的窗格留着别的标签；拆到 4 个就拆不动', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  const first = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  const root = first.nodes[first.rootId]
  assert.ok(isSplitNode(root))
  assert.equal(root.direction, 'row')
  assert.deepEqual(root.children, ['pane-1', 'pane-2'])
  assert.deepEqual(root.sizes, [0.5, 0.5])
  assert.deepEqual(pane(first, 'pane-1').tabs, ['chat'])
  assert.deepEqual(pane(first, 'pane-2').tabs, ['a.ts'])
  assert.equal(first.activePaneId, 'pane-2')
  assertInvariants(first)

  // 在 pane-2 前面竖着拆：新窗格排在上面，拖过去的标签搬进新窗格，pane-2 留着另一个
  const two = openTab(first, code('b.ts'))
  const before = splitPane(two, 'pane-2', 'column', 'b.ts', 'before')
  // 第二次拆出来的分割节点是表里的第二个 split
  const nested = split(before, 'split-2')
  assert.equal(nested.direction, 'column')
  assert.deepEqual(nested.children, ['pane-3', 'pane-2'])
  assert.deepEqual(pane(before, 'pane-3').tabs, ['b.ts'])
  assert.deepEqual(pane(before, 'pane-2').tabs, ['a.ts'])
  assert.equal(paneIds(before).length, 3)
  assertInvariants(before)

  // 第四个之后不再拆
  const four = splitPane(before, 'pane-1', 'row', 'chat', 'after')
  assert.equal(paneIds(four).length, 3, 'pane-1 只有 chat 一个标签，拆出去源窗格就空了：等于没拆')
  assert.equal(canSplit(four), true)
  const chatPane = paneOfTab(four, 'chat')
  assert.ok(chatPane !== null)
  const withTwo = openTab(four, code('c.ts'), chatPane)
  const fourPanes = splitPane(withTwo, chatPane, 'row', 'chat', 'after')
  assert.equal(paneIds(fourPanes).length, 4)
  assert.equal(canSplit(fourPanes), false)
  assert.equal(splitPane(fourPanes, chatPane, 'row', 'chat', 'after'), fourPanes)
  assertInvariants(fourPanes)
})

test('拆出去的是窗格里唯一的标签：源窗格空了收起，分割节点只剩一个孩子就撤掉——等于没拆', () => {
  const layout = openTab(defaultPaneLayout(), CHAT_TAB)
  const degenerate = splitPane(layout, 'pane-1', 'row', 'chat', 'after')
  assert.deepEqual(paneIds(degenerate), ['pane-2'])
  assert.equal(degenerate.rootId, 'pane-2')
  assert.deepEqual(pane(degenerate, 'pane-2').tabs, ['chat'])
  assertInvariants(degenerate)
})

test('挪标签：跨窗格挪过去并激活，源窗格空了收起；同一个窗格里挪是换位置', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  layout = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  layout = openTab(layout, code('b.ts'))
  assert.equal(paneOfTab(layout, 'b.ts'), 'pane-2', '新标签进焦点窗格')
  const moved = moveTab(layout, 'chat', 'pane-2', 0)
  assert.deepEqual(pane(moved, 'pane-2').tabs, ['chat', 'a.ts', 'b.ts'])
  assert.equal(pane(moved, 'pane-2').activeTabId, 'chat')
  assert.equal(moved.activePaneId, 'pane-2')
  assert.deepEqual(paneIds(moved), ['pane-2'], 'pane-1 被搬空就收起，根变成 pane-2')
  assertInvariants(moved)

  const reordered = moveTab(moved, 'b.ts', 'pane-2', 0)
  assert.deepEqual(pane(reordered, 'pane-2').tabs, ['b.ts', 'chat', 'a.ts'])
  assert.equal(reordered.activePaneId, 'pane-2')
  assertInvariants(reordered)
})

test('收起窗格：三份里收起中间那份，剩下两份比例归一；焦点若在收起的窗格上落到第一个窗格', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  layout = openTab(layout, code('b.ts'))
  layout = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  layout = openTab(layout, code('c.ts'), 'pane-1')
  layout = splitPane(layout, 'pane-2', 'row', 'b.ts', 'after')
  assert.deepEqual(paneIds(layout), ['pane-1', 'pane-2', 'pane-3'])
  const closed = closeTab(layout, 'a.ts')
  assert.deepEqual(paneIds(closed), ['pane-1', 'pane-3'])
  const root = closed.nodes[closed.rootId]
  assert.ok(isSplitNode(root))
  assert.deepEqual(root.children, ['pane-1', 'pane-3'])
  assert.ok(Math.abs(sum(root.sizes) - 1) < 1e-9)
  assert.equal(Object.keys(closed.nodes).length, 3, '收起的窗格与它的分割节点都从表里删掉')
  assert.equal('a.ts' in closed.tabs, false)
  assertInvariants(closed)

  const focused = focusPane(closed, 'pane-3')
  const emptied = closeTab(focused, 'b.ts')
  assert.equal(emptied.activePaneId, 'pane-1')
  assert.deepEqual(paneIds(emptied), ['pane-1'])
  assertInvariants(emptied)
})

test('关标签：激活位回落到窗格里最后一个；根窗格关空了也留着（空着）', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  const closed = closeTab(layout, 'a.ts')
  assert.deepEqual(pane(closed, 'pane-1').tabs, ['chat'])
  assert.equal(pane(closed, 'pane-1').activeTabId, 'chat')
  const none = closeTab(closed, 'chat')
  assert.deepEqual(pane(none, 'pane-1'), { id: 'pane-1', tabs: [], activeTabId: null })
  assert.equal(none.rootId, 'pane-1')
  assert.equal('chat' in none.tabs, false)
  assert.equal(closeTab(none, 'nope'), none)
  assertInvariants(none)
})

test('focusTab / focusPane：焦点窗格跟着标签走；不认识的 id 原样返回', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  layout = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  assert.equal(layout.activePaneId, 'pane-2')
  const focused = focusTab(layout, 'chat')
  assert.equal(focused.activePaneId, 'pane-1')
  assert.equal(focusTab(focused, 'nope'), focused)
  assert.equal(focusPane(focused, 'pane-2').activePaneId, 'pane-2')
  assert.equal(focusPane(focused, 'nope'), focused)
})

test('改比例：长度不对原样返回；夹到下限之上并归一到和为 1', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, code('a.ts'))
  layout = splitPane(layout, 'pane-1', 'row', 'a.ts', 'after')
  const root = layout.nodes[layout.rootId]
  assert.ok(isSplitNode(root))
  assert.equal(resizeSplit(layout, root.id, [1, 2, 3]), layout)
  assert.equal(resizeSplit(layout, 'pane-1', [1, 2]), layout)
  const resized = resizeSplit(layout, root.id, [0.02, 3])
  const sizes = split(resized, root.id).sizes
  assert.equal(sizes[0], PANE_MIN_SIZE)
  assert.ok(Math.abs(sum(sizes) - 1) < 1e-9)
  assertInvariants(resized)
})

test('normalizeSizes：按比例归一、坏值按平均、低于下限的抬起来、和精确为 1', () => {
  assert.deepEqual(normalizeSizes([0.3, 0.3, 0.3]), [0.334, 0.333, 0.333])
  assert.deepEqual(normalizeSizes([Number.NaN, 2]), [0.2, 0.8])
  assert.deepEqual(normalizeSizes([0.01, 0.01]), [0.5, 0.5])
  const four = normalizeSizes([0.02, 0.02, 0.02, 0.02])
  assert.ok(four.every((size) => size >= PANE_MIN_SIZE))
  assert.ok(Math.abs(sum(four) - 1) < 1e-9)
  assert.deepEqual(normalizeSizes([]), [])
})

test('窗口区与右侧边栏各改各的：只换窗口区右侧边栏不动，只换右侧边栏窗口区不动', () => {
  const doc = withPaneLayout(defaultLayout(), splitPane(openTab(openTab(defaultPaneLayout(), code('a.ts')), code('b.ts')), 'pane-1', 'row', 'a.ts', 'after'))
  // 只换窗口区，右侧边栏不动
  const changedPane = withPaneLayout(doc, openTab(doc.pane, CHAT_TAB))
  assert.deepEqual(changedPane.right, defaultRightSidebar())
  assert.deepEqual(paneIds(changedPane.pane), ['pane-1', 'pane-2'])
  // 只换右侧边栏，窗口区不动；原对象不改
  const changedRight = setRightSidebarView(doc, 'knowledge')
  assert.deepEqual(changedRight.pane, doc.pane)
  assert.equal(changedRight.right.collapsed, false)
  assert.equal(doc.right.collapsed, true, '原对象不改')
  assert.equal(toggleRightSidebar(changedRight).right.collapsed, true)
})

test('持久化往返一致；旧的 left/right、main/secondary、按上下文分套的（contexts）与坏数据整份回默认', () => {
  let doc = withPaneLayout(defaultLayout(), openTab(defaultPaneLayout(), CHAT_TAB))
  doc = setRightSidebarView(doc, 'knowledge')
  doc = setRightSidebarWidth(doc, 400)
  assert.deepEqual(deserializeLayout(serializeLayout(doc)), doc)
  // 旧布局里多出来的活动栏宽度键按不兼容、不迁移处理：读时忽略，别的字段照常读回来
  assert.deepEqual(
    deserializeLayout(JSON.stringify({ ...doc, activityWidth: 200, rightActivityWidth: 200 })),
    doc,
  )
  // 窗口区坏了整份回默认：布局坏了宁可空着，也不画一棵半截的树
  assert.deepEqual(deserializeLayout(JSON.stringify({ ...doc, pane: { nodes: 'nope' } })), defaultLayout())

  for (const raw of [
    null,
    '',
    'not json',
    '{"type":"split","children":[]}',
    '{"left":{"tabs":[]},"right":{"tabs":[]}}',
    '{"main":{"tabs":[]},"secondary":{"tabs":[],"collapsed":true},"activityWidth":48}',
    '{"contexts":{"personal":{"nodes":{"pane-1":{"id":"pane-1","tabs":[],"activeTabId":null}},"rootId":"pane-1","activePaneId":"pane-1","tabs":{}}}}',
    '{"contexts":"nope"}',
    '{"pane":"nope"}',
  ]) {
    assert.deepEqual(deserializeLayout(String(raw)), defaultLayout(), String(raw))
  }
})

test('窗口区坏了（悬空节点、有环、叶子超 4、焦点不在叶子上）整份回默认；右侧边栏坏了自己回默认，窗口区照常', () => {
  const goodPane = { nodes: { 'pane-1': { id: 'pane-1', tabs: ['chat'], activeTabId: 'chat' } }, rootId: 'pane-1', activePaneId: 'pane-1', tabs: { chat: CHAT_TAB } }
  const badPane = { nodes: { 'pane-1': { id: 'pane-1', tabs: [], activeTabId: null }, orphan: { id: 'orphan', tabs: [], activeTabId: null } }, rootId: 'pane-1', activePaneId: 'pane-1', tabs: {} }
  assert.deepEqual(deserializeLayout(JSON.stringify({ pane: badPane })), defaultLayout())
  const doc = deserializeLayout(JSON.stringify({ pane: goodPane, right: { view: 'nope', collapsed: 'yes' } }))
  assert.deepEqual(doc.pane, goodPane)
  assert.deepEqual(doc.right, { view: 'knowledge', collapsed: false })
})

test('读取时把不合规的地方修正：比例归一、不在表里的标签引用去掉、重复出现的标签只算第一次、表里没人引用的标签丢掉', () => {
  const raw = JSON.stringify({
    pane: {
          nodes: {
            'split-1': { id: 'split-1', direction: 'row', children: ['pane-1', 'pane-2'], sizes: [0.02, 6] },
            'pane-1': { id: 'pane-1', tabs: ['ghost', 'a', 'b'], activeTabId: 'ghost' },
            'pane-2': { id: 'pane-2', tabs: ['b', 'c'], activeTabId: 'b' },
          },
          rootId: 'split-1',
          activePaneId: 'pane-1',
          tabs: { a: code('a'), b: code('b'), c: code('c'), lonely: code('lonely') },
    },
    right: { view: 'nope', collapsed: 'yes' },
  })
  const doc = deserializeLayout(raw)
  assert.deepEqual(split(doc.pane, 'split-1').sizes, [PANE_MIN_SIZE, 0.88])
  assert.deepEqual(pane(doc.pane, 'pane-1').tabs, ['a', 'b'])
  assert.equal(pane(doc.pane, 'pane-1').activeTabId, 'b', '激活位不在剩下的标签里就回落到最后一个')
  assert.deepEqual(pane(doc.pane, 'pane-2').tabs, ['c'])
  assert.equal('lonely' in doc.pane.tabs, false)
  assert.deepEqual(doc.right, { view: 'knowledge', collapsed: false })
  assertInvariants(doc.pane)
})

test('改标签标题：只动那一个，不认识的 id 原样返回', () => {
  const layout = openTab(defaultPaneLayout(), CHAT_TAB)
  assert.equal(retitleTab(layout, 'chat', '新').tabs.chat.title, '新')
  assert.equal(retitleTab(layout, 'nope', '新'), layout)
})

test('左右侧边栏：宽度夹在各自范围内，切视图顺手拉开', () => {
  const layout = defaultLayout()
  const shown = setSidebarView(toggleSidebar(layout), 'files')
  assert.equal(shown.sidebar.collapsed, false)
  assert.equal(setSidebarWidth(shown, 9999).sidebar.width, SIDEBAR_MAX_WIDTH)
  assert.equal(setSidebarWidth(shown, 10).sidebar.width, SIDEBAR_MIN_WIDTH)
  assert.equal(setRightSidebarWidth(shown, 9999).rightSidebarWidth, RIGHT_SIDEBAR_MAX_WIDTH)
  assert.equal(setRightSidebarWidth(shown, 10).rightSidebarWidth, RIGHT_SIDEBAR_MIN_WIDTH)
  assert.equal(setRightSidebarWidth(shown, Number.NaN).rightSidebarWidth, RIGHT_SIDEBAR_DEFAULT_WIDTH)
})

test('侧边栏坏字段各回各的默认，不连累窗口区', () => {
  const layout = defaultLayout()
  const raw = JSON.stringify({ ...layout, sidebar: { view: 'nope', collapsed: 1, width: 'wide' } })
  const restored = deserializeLayout(raw)
  assert.deepEqual(restored.sidebar, defaultSidebar())
  assert.deepEqual(restored.pane, layout.pane)
})

test('标签表里的键与标签自己的 id 对不上（手改坏的配置）时丢弃这个标签，不留下关不掉的标签', () => {
  const raw = JSON.stringify({
    pane: {
      nodes: { 'pane-1': { id: 'pane-1', tabs: ['a', 'b'], activeTabId: 'a' } },
      rootId: 'pane-1',
      activePaneId: 'pane-1',
      // a 那一条的 id 写成了别的：窗格引的是 a，表里的对象却叫 z
      tabs: { a: { id: 'z', kind: 'code', title: 'a', filePath: 'a' }, b: code('b') },
    },
  })
  const doc = deserializeLayout(raw)
  assert.deepEqual(pane(doc.pane, 'pane-1').tabs, ['b'], '键与 id 不一致的标签不算数')
  assert.equal(activeTab(doc.pane)?.id, 'b', '激活位回落到还在的那个标签')
  assertInvariants(doc.pane)
})

test('对话标签：一条会话一个标签 id；空白对话每次一个新 id；标签绑上会话只填 sessionId 与标题，id 不动', () => {
  assert.equal(chatTabId('s1'), 'chat:s1')
  const tab = chatTabFor({ id: 's1', title: '' })
  assert.deepEqual([tab.id, tab.kind, tab.title, tab.sessionId], ['chat:s1', 'chat', '新对话', 's1'])
  const blank = newBlankChatTab()
  const another = newBlankChatTab()
  assert.notEqual(blank.id, another.id)
  assert.equal(blank.sessionId, undefined)
  let layout = openTab(defaultPaneLayout(), blank)
  layout = bindTab(layout, blank.id, 's9', '第一条')
  assert.equal(layout.tabs[blank.id].sessionId, 's9')
  assert.equal(layout.tabs[blank.id].title, '第一条')
  assert.deepEqual(pane(layout, 'pane-1').tabs, [blank.id], '标签 id 不动：窗格里的位置与焦点都不变')
  assert.equal(bindTab(layout, 'nope', 's9', 'x'), layout)
})

test('焦点窗格里激活的那个标签：空窗格是 null；开一个就是它；换个窗格激活看那个窗格的', () => {
  assert.equal(activeTab(defaultPaneLayout()), null)
  const note: LayoutTab = {
    id: 'd1',
    kind: 'note',
    title: '笔记',
    documentId: 'd1',
    workspaceRoot: 'L:\\proj\\WemNotes',
  }
  const opened = openTab(defaultPaneLayout(), note)
  assert.deepEqual(activeTab(opened), note)
  const split = splitPane(opened, 'pane-1', 'row', 'd1', 'before')
  assert.deepEqual(activeTab(split), note, '搬到新窗格的标签是焦点窗格激活的那个')
})

test('笔记标签记着它属于哪个知识库（根的路径）：跟着布局一起存、一起读回来', () => {
  const note: LayoutTab = {
    id: 'd1',
    kind: 'note',
    title: '笔记',
    documentId: 'd1',
    workspaceRoot: 'L:\\proj\\WemNotes',
  }
  const doc = defaultLayout()
  const withNote = withPaneLayout(doc, openTab(doc.pane, note))
  assert.deepEqual(deserializeLayout(serializeLayout(withNote)).pane.tabs['d1'], note)
})

test('终端标签不落盘：序列化滤掉终端标签、激活位回落，读回来也没有它', () => {
  const terminal: LayoutTab = { id: 'terminal:term-1', kind: 'terminal', title: '终端', terminalId: 'term-1' }
  const layout = openTab(openTab(defaultPaneLayout(), CHAT_TAB), terminal)
  const doc = withPaneLayout(defaultLayout(), layout)
  const raw = serializeLayout(doc)
  assert.equal(raw.includes('terminal'), false, '持久化文档里不该有终端标签或 terminalId')
  const back = deserializeLayout(raw)
  assert.deepEqual(Object.keys(back.pane.tabs), ['chat'])
  assert.deepEqual(pane(back.pane, 'pane-1').tabs, ['chat'])
  assert.equal(activeTab(back.pane)?.id, 'chat', '激活位从终端标签回落到剩下的标签')

  const onlyTerminal = withPaneLayout(defaultLayout(), openTab(defaultPaneLayout(), terminal))
  const empty = deserializeLayout(serializeLayout(onlyTerminal))
  assert.deepEqual(pane(empty.pane, 'pane-1').tabs, [], '根窗格只剩终端时存成空窗格，读回来也是空窗格')
  assertInvariants(empty.pane)
})

test('手改或旧版本配置里带着终端标签：反序列化按关标签忽略掉，别的标签都在', () => {
  const terminal: LayoutTab = { id: 'terminal:term-1', kind: 'terminal', title: '终端', terminalId: 'term-1' }
  const paneDoc = openTab(openTab(defaultPaneLayout(), CHAT_TAB), terminal)
  // 绕过 serializeLayout，直接模拟一份带终端标签的配置
  const raw = JSON.stringify({ ...defaultLayout(), pane: paneDoc })
  const back = deserializeLayout(raw)
  assert.deepEqual(Object.keys(back.pane.tabs), ['chat'])
  assert.equal(activeTab(back.pane)?.id, 'chat')
  assertInvariants(back.pane)
})
