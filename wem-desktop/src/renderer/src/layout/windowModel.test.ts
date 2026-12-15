import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  ACTIVITY_DEFAULT_WIDTH,
  CHAT_TAB,
  MAX_PANES,
  PANE_MIN_SIZE,
  RIGHT_SIDEBAR_DEFAULT_WIDTH,
  RIGHT_SIDEBAR_MAX_WIDTH,
  RIGHT_SIDEBAR_MIN_WIDTH,
  SIDEBAR_CONTEXT_VIEWS,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_VIEWS,
  canSplit,
  closeTab,
  closeTabsOutside,
  contextLayoutOf,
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
  openTab,
  paneIds,
  paneOfTab,
  retitleTab,
  resizeSplit,
  serializeLayout,
  setActivityWidth,
  setRightActivityWidth,
  setRightSidebarView,
  setRightSidebarWidth,
  setSidebarView,
  setSidebarWidth,
  splitPane,
  toggleRightSidebar,
  toggleSidebar,
  withContextLayout,
  withPaneLayout,
} from './windowModel.ts'
import type { PaneLayout, PaneNode, SplitNode } from './windowModel.ts'

type Layout = PaneLayout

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

test('默认：一块空窗格、焦点在它；文档里没有任何上下文、右侧边栏收着', () => {
  const layout = defaultLayout()
  assert.deepEqual(layout.contexts, {})
  assert.equal(layout.activityWidth, ACTIVITY_DEFAULT_WIDTH)
  assert.equal(layout.rightActivityWidth, ACTIVITY_DEFAULT_WIDTH)
  assert.deepEqual(layout.sidebar, { view: 'sessions', collapsed: false, width: SIDEBAR_DEFAULT_WIDTH })
  assert.equal(layout.rightSidebarWidth, RIGHT_SIDEBAR_DEFAULT_WIDTH)
  assert.deepEqual(contextLayoutOf(layout, 'personal'), { pane: defaultPaneLayout(), right: defaultRightSidebar() })
  assert.deepEqual(paneIds(defaultPaneLayout()), ['pane-1'])
  assert.equal(canSplit(defaultPaneLayout()), true)
})

test('侧边栏视图：个人主页只有对话，工作台是文件与对话；两边合起来正好是全部视图', () => {
  assert.deepEqual(SIDEBAR_CONTEXT_VIEWS.personal, ['sessions'])
  assert.deepEqual(SIDEBAR_CONTEXT_VIEWS.workbench, ['files', 'sessions'])
  const all = [...new Set([...SIDEBAR_CONTEXT_VIEWS.personal, ...SIDEBAR_CONTEXT_VIEWS.workbench])]
  assert.deepEqual(all.toSorted(), [...SIDEBAR_VIEWS].toSorted())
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

test('按上下文分别存：个人主页与两个工作台的窗格树、右侧边栏互不影响', () => {
  let doc = defaultLayout()
  doc = withPaneLayout(doc, 'personal', openTab(defaultPaneLayout(), CHAT_TAB))
  const workbench = splitPane(openTab(openTab(defaultPaneLayout(), code('a.ts')), code('b.ts')), 'pane-1', 'row', 'a.ts', 'after')
  doc = withPaneLayout(doc, 'workbench:L:\\A', workbench)
  doc = withContextLayout(doc, 'workbench:L:\\B', {
    pane: defaultPaneLayout(),
    right: { view: 'knowledge', collapsed: false },
  })
  assert.deepEqual(contextLayoutOf(doc, 'personal').pane.tabs.chat.title, '会话')
  assert.deepEqual(paneIds(contextLayoutOf(doc, 'workbench:L:\\A').pane), ['pane-1', 'pane-2'])
  assert.equal(contextLayoutOf(doc, 'workbench:L:\\B').right.collapsed, false)
  // 只换窗口区，右侧边栏不动；只换右侧边栏，窗口区不动
  const changedPane = withPaneLayout(doc, 'workbench:L:\\B', openTab(defaultPaneLayout(), CHAT_TAB))
  assert.equal(contextLayoutOf(changedPane, 'workbench:L:\\B').right.collapsed, false)
  const changedRight = setRightSidebarView(doc, 'workbench:L:\\A', 'knowledge')
  assert.deepEqual(contextLayoutOf(changedRight, 'workbench:L:\\A').pane, contextLayoutOf(doc, 'workbench:L:\\A').pane)
  assert.equal(contextLayoutOf(changedRight, 'workbench:L:\\A').right.collapsed, false)
  assert.equal(contextLayoutOf(doc, 'workbench:L:\\A').right.collapsed, true, '原对象不改')
  // 右侧边栏按上下文各记各的：把 B 合上，A 不受影响
  const toggledB = toggleRightSidebar(doc, 'workbench:L:\\B')
  assert.equal(contextLayoutOf(toggledB, 'workbench:L:\\B').right.collapsed, true)
  assert.equal(contextLayoutOf(toggledB, 'workbench:L:\\A').right.collapsed, true)
  assert.equal('workbench:L:\\C' in doc.contexts, false)
  assert.deepEqual(contextLayoutOf(doc, 'workbench:L:\\C'), { pane: defaultPaneLayout(), right: defaultRightSidebar() })
})

test('持久化往返一致；旧的 left/right、main/secondary、没有 contexts 的与坏数据整份回默认', () => {
  let doc = withPaneLayout(defaultLayout(), 'personal', openTab(defaultPaneLayout(), CHAT_TAB))
  doc = setRightSidebarView(doc, 'personal', 'knowledge')
  doc = setRightActivityWidth(doc, 168)
  doc = setRightSidebarWidth(doc, 400)
  assert.deepEqual(deserializeLayout(serializeLayout(doc)), doc)

  for (const raw of [
    null,
    '',
    'not json',
    '{"type":"split","children":[]}',
    '{"left":{"tabs":[]},"right":{"tabs":[]}}',
    '{"main":{"tabs":[]},"secondary":{"tabs":[],"collapsed":true},"activityWidth":48}',
    '{"contexts":{"personal":{"nodes":{"pane-1":{"id":"pane-1","tabs":[],"activeTabId":null}},"rootId":"pane-1","activePaneId":"pane-1","tabs":{}}}}',
    '{"contexts":"nope"}',
  ]) {
    assert.deepEqual(deserializeLayout(String(raw)), defaultLayout(), String(raw))
  }
})

test('某个上下文坏了只丢它：悬空节点、有环、叶子超 4、焦点不在叶子上都算坏；别的上下文照常', () => {
  const good = {
    pane: { nodes: { 'pane-1': { id: 'pane-1', tabs: ['chat'], activeTabId: 'chat' } }, rootId: 'pane-1', activePaneId: 'pane-1', tabs: { chat: CHAT_TAB } },
    right: { view: 'knowledge', collapsed: true },
  }
  const bad = {
    pane: { nodes: { 'pane-1': { id: 'pane-1', tabs: [], activeTabId: null }, orphan: { id: 'orphan', tabs: [], activeTabId: null } }, rootId: 'pane-1', activePaneId: 'pane-1', tabs: {} },
  }
  const doc = deserializeLayout(JSON.stringify({ contexts: { personal: good, bad } }))
  assert.deepEqual(Object.keys(doc.contexts), ['personal'])
  assert.deepEqual(contextLayoutOf(doc, 'personal'), good)
})

test('读取时把不合规的地方修正：比例归一、不在表里的标签引用去掉、重复出现的标签只算第一次、表里没人引用的标签丢掉', () => {
  const raw = JSON.stringify({
    contexts: {
      personal: {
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
      },
    },
  })
  const layout = contextLayoutOf(deserializeLayout(raw), 'personal')
  assert.deepEqual(split(layout.pane, 'split-1').sizes, [PANE_MIN_SIZE, 0.88])
  assert.deepEqual(pane(layout.pane, 'pane-1').tabs, ['a', 'b'])
  assert.equal(pane(layout.pane, 'pane-1').activeTabId, 'b', '激活位不在剩下的标签里就回落到最后一个')
  assert.deepEqual(pane(layout.pane, 'pane-2').tabs, ['c'])
  assert.equal('lonely' in layout.pane.tabs, false)
  assert.deepEqual(layout.right, { view: 'knowledge', collapsed: false })
  assertInvariants(layout.pane)
})

test('改标签标题：只动那一个，不认识的 id 原样返回', () => {
  const layout = openTab(defaultPaneLayout(), CHAT_TAB)
  assert.equal(retitleTab(layout, 'chat', '新').tabs.chat.title, '新')
  assert.equal(retitleTab(layout, 'nope', '新'), layout)
})

test('左右侧边栏与两条活动栏：宽度夹在各自范围内，右侧的开合按上下文', () => {
  const layout = defaultLayout()
  const shown = setSidebarView(toggleSidebar(layout), 'files')
  assert.equal(shown.sidebar.collapsed, false)
  assert.equal(setSidebarWidth(shown, 9999).sidebar.width, SIDEBAR_MAX_WIDTH)
  assert.equal(setSidebarWidth(shown, 10).sidebar.width, SIDEBAR_MIN_WIDTH)
  assert.equal(setActivityWidth(shown, 9999).activityWidth, 280)
  assert.equal(setRightActivityWidth(shown, 10).rightActivityWidth, 48)
  assert.equal(setRightSidebarWidth(shown, 9999).rightSidebarWidth, RIGHT_SIDEBAR_MAX_WIDTH)
  assert.equal(setRightSidebarWidth(shown, 10).rightSidebarWidth, RIGHT_SIDEBAR_MIN_WIDTH)
  assert.equal(setRightSidebarWidth(shown, Number.NaN).rightSidebarWidth, RIGHT_SIDEBAR_DEFAULT_WIDTH)
})

test('侧边栏坏字段各回各的默认，不连累上下文', () => {
  const layout = defaultLayout()
  const raw = JSON.stringify({ ...layout, sidebar: { view: 'nope', collapsed: 1, width: 'wide' } })
  const restored = deserializeLayout(raw)
  assert.deepEqual(restored.sidebar, defaultSidebar())
  assert.deepEqual(restored.contexts, layout.contexts)
})

test('换文件夹：旧文件夹的 code / note 标签关掉，新文件夹的与会话标签留着', () => {
  let layout = openTab(defaultPaneLayout(), CHAT_TAB)
  layout = openTab(layout, { id: 'L:/A/x.ts', kind: 'code', title: 'x.ts', filePath: 'L:/A/x.ts' })
  layout = openTab(layout, { id: 'L:/B/y.ts', kind: 'code', title: 'y.ts', filePath: 'L:/B/y.ts' })
  layout = openTab(layout, { id: 'doc-old', kind: 'note', title: '旧库文档', workspace: 'ws-old' })
  layout = openTab(layout, { id: 'doc-new', kind: 'note', title: '新库文档', workspace: 'ws-new' })

  const switched = closeTabsOutside(layout, 'l:\\b', 'ws-new')
  assert.deepEqual(Object.keys(switched.tabs).toSorted(), ['L:/B/y.ts', 'chat', 'doc-new'])
  assert.equal(pane(switched, 'pane-1').activeTabId, 'doc-new')

  // 知识库还没打开：note 先不判，code 照判
  const noWorkspace = closeTabsOutside(layout, 'L:\\B', null)
  assert.deepEqual(Object.keys(noWorkspace.tabs).toSorted(), ['L:/B/y.ts', 'chat', 'doc-new', 'doc-old'])

  // 没有文件夹：code 全关，note 按工作空间判
  const noFolder = closeTabsOutside(layout, null, 'ws-new')
  assert.deepEqual(Object.keys(noFolder.tabs).toSorted(), ['chat', 'doc-new'])
  assertInvariants(noFolder)
})
