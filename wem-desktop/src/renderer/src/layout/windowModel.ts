/**
 * 窗口区模型：可分屏的窗格树 + 一张全局唯一的标签表
 *
 * 窗口区是一棵分割树：叶子是窗格（一组标签），枝是分割节点（横排或竖排，带每份的比例）。
 * 没有主副之分、没有折叠，只有拆与合：拖标签到窗格边缘拆出新窗格，拖回已有窗格并入，
 * 窗格空了自动收起。叶子最多 4 个。
 *
 * 不变量（所有操作都守，读取时校验）：
 *   - 叶子 ≤ 4；分割节点至少两个孩子；sizes 与 children 等长、每项 ≥ PANE_MIN_SIZE、和为 1；
 *   - 一个标签只在一个窗格里；activeTabId 要么是 null 要么在自己窗格的 tabs 里；
 *   - 根窗格可以空着（默认状态）；非根窗格至少一个标签。
 *
 * Layout 是整份持久化文档：窗格树 + 右侧边栏的开合与选中 + 左右两条活动栏的宽度 + 左侧边栏 +
 * 右侧边栏的宽度。标签只有一套：侧边栏里点开什么都开到窗口区的标签里，窗口区不随任何东西整体换。
 * 读回来的文档先校验，认不出的整份回默认（见 deserializeLayout）。
 */

// 用相对路径并带 .ts 后缀：这份模型的单测跑在 node --test 里，不解析 @/ 别名，也不补后缀

export type TabId = string
export type NodeId = string
export type PaneId = string

/**
 * 标签种类：只有「看得见内容」的几种。对话列表与文件树是侧边栏视图、设置是弹窗，都不是标签。
 */
export type TabKind = 'chat' | 'assistant' | 'note' | 'code'

export const TAB_KINDS: readonly TabKind[] = ['chat', 'assistant', 'note', 'code']

export interface LayoutTab {
  id: string
  kind: TabKind
  title: string
  documentId?: string
  filePath?: string
  /**
   * 笔记标签属于哪个知识库：知识库根目录的规范路径。句柄只在一回 daemon 里有效，不能进布局；
   * 根路径跨重启不变，读的时候按它在打开着的知识库里找句柄
   */
  workspaceRoot?: string
  /** 对话标签开的是哪条会话（还没建会话的空白对话没有这个字段，id 是 chat:new:…） */
  sessionId?: string
}

export type SplitDirection = 'row' | 'column'

/** 枝：几个孩子横排（row）或竖排（column），sizes 是每份的比例 */
export interface SplitNode {
  id: NodeId
  direction: SplitDirection
  children: NodeId[]
  sizes: number[]
}

/** 叶：一组标签 */
export interface PaneNode {
  id: NodeId
  tabs: TabId[]
  activeTabId: TabId | null
}

export type SplitTreeNode = SplitNode | PaneNode

/** 一个上下文的窗口区：节点表 + 根 + 焦点窗格；标签单独一张表，全局唯一 */
export interface PaneLayout {
  nodes: Record<NodeId, SplitTreeNode>
  rootId: NodeId
  activePaneId: PaneId
  tabs: Record<TabId, LayoutTab>
}

/**
 * 左侧侧边栏显示哪个视图，一次一个。个人空间只有「对话」（列的是个人空间路径下的对话）；
 * 工作台是「文件 / 对话」（列的是工作台选中的那个文件夹的）——对话两边都有，但归属的文件夹不同，所以是两个视图
 */
export type SidebarView = 'personal' | 'files' | 'sessions'

export const SIDEBAR_VIEWS: readonly SidebarView[] = ['personal', 'files', 'sessions']
/** 工作台那两条视图，顺序就是侧边栏里切换按钮的顺序 */
export const WORKBENCH_VIEWS: readonly SidebarView[] = ['files', 'sessions']

/** 右侧侧边栏（跟着当前内容走的参考）显示哪个视图。现在只有知识库一项 */
export type RightSidebarView = 'knowledge'

export const RIGHT_SIDEBAR_VIEWS: readonly RightSidebarView[] = ['knowledge']

/** 右侧边栏的开合与选中；宽度是全局的尺寸，在 Layout 上 */
export interface RightSidebarState {
  view: RightSidebarView
  collapsed: boolean
}

export interface SidebarState {
  view: SidebarView
  collapsed: boolean
  width: number
}

export interface Layout {
  pane: PaneLayout
  right: RightSidebarState
  activityWidth: number
  sidebar: SidebarState
  rightActivityWidth: number
  /** 右侧边栏的宽度（开合与选中见 right） */
  rightSidebarWidth: number
}

/** 窗格上限：再多每个窗格都只剩下几行，反而看不清 */
export const MAX_PANES = 4
/** 每份比例的下限：再窄连标签名都放不下 */
export const PANE_MIN_SIZE = 0.12

export const ACTIVITY_DEFAULT_WIDTH = 48
export const ACTIVITY_MIN_WIDTH = 48
export const ACTIVITY_MAX_WIDTH = 280
/** 拉过这个宽度才显示「图标 + 文字」：图标格 32 + 内边距 + 四字标签约 48 才放得下 */
export const ACTIVITY_LABEL_THRESHOLD = 120

export function clampActivityWidth(width: number): number {
  if (!Number.isFinite(width)) return ACTIVITY_DEFAULT_WIDTH
  return Math.min(ACTIVITY_MAX_WIDTH, Math.max(ACTIVITY_MIN_WIDTH, Math.round(width)))
}

export const SIDEBAR_DEFAULT_WIDTH = 260
export const SIDEBAR_MIN_WIDTH = 180
export const SIDEBAR_MAX_WIDTH = 520
export const RIGHT_SIDEBAR_DEFAULT_WIDTH = 300
export const RIGHT_SIDEBAR_MIN_WIDTH = 220
export const RIGHT_SIDEBAR_MAX_WIDTH = 560

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return SIDEBAR_DEFAULT_WIDTH
  return Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(width)))
}

export function clampRightSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return RIGHT_SIDEBAR_DEFAULT_WIDTH
  return Math.min(RIGHT_SIDEBAR_MAX_WIDTH, Math.max(RIGHT_SIDEBAR_MIN_WIDTH, Math.round(width)))
}

/** 助手标签的 id（只有一条全局助手会话，开在一个固定标签里） */
export const ASSISTANT_TAB_ID = 'assistant'

/** 一条会话的对话标签 id：一条会话一个标签（同一会话点两次就是切到它那个标签） */
export function chatTabId(sessionId: string): string {
  return `chat:${sessionId}`
}

/** 一条会话的对话标签 */
export function chatTabFor(session: { id: string; title: string }): LayoutTab {
  return { id: chatTabId(session.id), kind: 'chat', title: session.title || '新对话', sessionId: session.id }
}

let blankChatSeq = 0

/** 一块还没建会话的空白对话标签：每次新建都是自己的标签（id 里带时间戳与序号，重启后不撞已经存下的） */
export function newBlankChatTab(): LayoutTab {
  blankChatSeq += 1
  return { id: `chat:new:${Date.now().toString(36)}-${blankChatSeq}`, kind: 'chat', title: '新对话' }
}

/** 默认侧边栏：开着、在个人空间 */
export function defaultSidebar(): SidebarState {
  return { view: 'personal', collapsed: false, width: SIDEBAR_DEFAULT_WIDTH }
}

/** 默认窗口区：一块空窗格，焦点在它 */
export function defaultPaneLayout(): PaneLayout {
  return {
    nodes: { 'pane-1': { id: 'pane-1', tabs: [], activeTabId: null } },
    rootId: 'pane-1',
    activePaneId: 'pane-1',
    tabs: {},
  }
}

export function defaultRightSidebar(): RightSidebarState {
  return { view: 'knowledge', collapsed: true }
}

/** 默认文档：一块空窗格、右侧边栏收着、侧边栏在个人空间 */
export function defaultLayout(): Layout {
  return {
    pane: defaultPaneLayout(),
    right: defaultRightSidebar(),
    activityWidth: ACTIVITY_DEFAULT_WIDTH,
    sidebar: defaultSidebar(),
    rightActivityWidth: ACTIVITY_DEFAULT_WIDTH,
    rightSidebarWidth: RIGHT_SIDEBAR_DEFAULT_WIDTH,
  }
}

/** 只换窗口区，别的字段不动 */
export function withPaneLayout(layout: Layout, pane: PaneLayout): Layout {
  return { ...layout, pane }
}

/** 只换右侧边栏的开合与选中，窗口区不动 */
export function withRightSidebar(layout: Layout, right: RightSidebarState): Layout {
  return { ...layout, right }
}

// ─── 查询 ─────────────────────────────────────────────────────

export function isSplitNode(node: SplitTreeNode | undefined): node is SplitNode {
  return node !== undefined && 'direction' in node
}

export function isPaneNode(node: SplitTreeNode | undefined): node is PaneNode {
  return node !== undefined && 'tabs' in node
}

function paneNode(layout: PaneLayout, paneId: NodeId): PaneNode | null {
  const node = layout.nodes[paneId]
  return isPaneNode(node) ? node : null
}

/** 叶子窗格，按树的前序排 */
export function paneIds(layout: PaneLayout): PaneId[] {
  const out: PaneId[] = []
  const walk = (id: NodeId): void => {
    const node = layout.nodes[id]
    if (node === undefined) return
    if (isSplitNode(node)) node.children.forEach(walk)
    else out.push(node.id)
  }
  walk(layout.rootId)
  return out
}

export function canSplit(layout: PaneLayout): boolean {
  return paneIds(layout).length < MAX_PANES
}

/** 标签所在的窗格；不在任何窗格里是 null */
export function paneOfTab(layout: PaneLayout, tabId: TabId): PaneId | null {
  for (const paneId of paneIds(layout)) {
    if (paneNode(layout, paneId)?.tabs.includes(tabId)) return paneId
  }
  return null
}

/** 焦点窗格里激活的那个标签；焦点窗格没有激活标签（空窗格、或 id 对不上表）是 null */
export function activeTab(layout: PaneLayout): LayoutTab | null {
  const pane = paneNode(layout, layout.activePaneId)
  if (pane === null || pane.activeTabId === null) return null
  return layout.tabs[pane.activeTabId] ?? null
}


// ─── 变更（都给新对象，不改传入的那份）───────────────────────────

/** 开一个标签：已经在某个窗格里就切过去，否则开到指定窗格（默认是焦点窗格）并激活 */
export function openTab(layout: PaneLayout, tab: LayoutTab, paneId: PaneId = layout.activePaneId): PaneLayout {
  if (layout.tabs[tab.id] !== undefined) return focusTab(layout, tab.id)
  const pane = paneNode(layout, paneId)
  if (pane === null) return layout
  return {
    ...layout,
    tabs: { ...layout.tabs, [tab.id]: tab },
    nodes: { ...layout.nodes, [paneId]: { ...pane, tabs: [...pane.tabs, tab.id], activeTabId: tab.id } },
    activePaneId: paneId,
  }
}

export function focusTab(layout: PaneLayout, tabId: TabId): PaneLayout {
  const paneId = paneOfTab(layout, tabId)
  const pane = paneId === null ? null : paneNode(layout, paneId)
  if (paneId === null || pane === null) return layout
  return {
    ...layout,
    nodes: { ...layout.nodes, [paneId]: { ...pane, activeTabId: tabId } },
    activePaneId: paneId,
  }
}

export function focusPane(layout: PaneLayout, paneId: PaneId): PaneLayout {
  return paneNode(layout, paneId) === null ? layout : { ...layout, activePaneId: paneId }
}

/** 关一个标签：从窗格里摘掉、从表里删掉；激活位回落到最后一个，窗格空了收起 */
export function closeTab(layout: PaneLayout, tabId: TabId): PaneLayout {
  if (layout.tabs[tabId] === undefined) return layout
  const paneId = paneOfTab(layout, tabId)
  const tabs = { ...layout.tabs }
  delete tabs[tabId]
  const next = paneId === null ? layout : removeFromPane(layout, paneId, tabId)
  return { ...next, tabs }
}

/**
 * 把标签挪到某个窗格（index 默认末尾）并激活。源窗格空了就收起（根窗格除外）；
 * 在同一个窗格里挪只是换位置。
 */
export function moveTab(layout: PaneLayout, tabId: TabId, toPaneId: PaneId, index?: number): PaneLayout {
  if (layout.tabs[tabId] === undefined) return layout
  const target = paneNode(layout, toPaneId)
  if (target === null) return layout
  const from = paneOfTab(layout, tabId)
  if (from === null) return layout

  if (from === toPaneId) {
    const others = target.tabs.filter((candidate) => candidate !== tabId)
    others.splice(index === undefined ? others.length : clampIndex(index, others.length), 0, tabId)
    return {
      ...layout,
      nodes: { ...layout.nodes, [toPaneId]: { ...target, tabs: others, activeTabId: tabId } },
      activePaneId: toPaneId,
    }
  }

  const removed = removeFromPane(layout, from, tabId)
  const targetAfter = paneNode(removed, toPaneId)
  if (targetAfter === null) return layout
  const tabs = [...targetAfter.tabs]
  tabs.splice(index === undefined ? tabs.length : clampIndex(index, tabs.length), 0, tabId)
  return {
    ...removed,
    nodes: { ...removed.nodes, [toPaneId]: { ...targetAfter, tabs, activeTabId: tabId } },
    activePaneId: toPaneId,
  }
}

/**
 * 把 paneId 拆成两个：新建一个空窗格放在它旁边（direction 横排还是竖排，placement 在前还是在后），
 * 两者装进一个新的分割节点，再把 tabId 挪进新窗格。窗格已满（4 个）或标签不存在就原样返回。
 */
export function splitPane(
  layout: PaneLayout,
  paneId: PaneId,
  direction: SplitDirection,
  tabId: TabId,
  placement: 'before' | 'after',
): PaneLayout {
  if (!canSplit(layout) || layout.tabs[tabId] === undefined || paneNode(layout, paneId) === null) return layout
  const newPane = nextId(layout.nodes, 'pane-')
  const split = nextId(layout.nodes, 'split-')
  const children = placement === 'before' ? [newPane, paneId] : [paneId, newPane]
  const nodes: Record<NodeId, SplitTreeNode> = {
    ...layout.nodes,
    [newPane]: { id: newPane, tabs: [], activeTabId: null },
    [split]: { id: split, direction, children, sizes: [0.5, 0.5] },
  }
  const parent = parentOf(layout.nodes, layout.rootId, paneId)
  const rootId = parent === null ? split : layout.rootId
  if (parent !== null) {
    nodes[parent.node.id] = {
      ...parent.node,
      children: parent.node.children.map((child) => (child === paneId ? split : child)),
    }
  }
  return moveTab({ ...layout, nodes, rootId }, tabId, newPane)
}

/** 改分割节点各份的比例：长度不对原样返回；值夹到下限之上再归一到和为 1 */
export function resizeSplit(layout: PaneLayout, splitId: NodeId, sizes: number[]): PaneLayout {
  const node = layout.nodes[splitId]
  if (!isSplitNode(node) || sizes.length !== node.children.length) return layout
  return { ...layout, nodes: { ...layout.nodes, [splitId]: { ...node, sizes: normalizeSizes(sizes) } } }
}

/** 改标签标题（文档标题编辑或改名后同步到标签上） */
export function retitleTab(layout: PaneLayout, tabId: TabId, title: string): PaneLayout {
  const tab = layout.tabs[tabId]
  if (tab === undefined) return layout
  return { ...layout, tabs: { ...layout.tabs, [tabId]: { ...tab, title } } }
}

/**
 * 空白对话的标签绑上它建出来的会话（第一句话发出后）：id 不动（分片按标签 id 存着，
 * 换 id 会让面板重挂、正在发的这条丢上下文），只把 sessionId 与标题填上
 */
export function bindTab(layout: PaneLayout, tabId: TabId, sessionId: string, title: string): PaneLayout {
  const tab = layout.tabs[tabId]
  if (tab === undefined) return layout
  return { ...layout, tabs: { ...layout.tabs, [tabId]: { ...tab, sessionId, title } } }
}

// ─── 文档级变更（侧边栏、活动栏）─────────────────────────────────

export function setActivityWidth(layout: Layout, width: number): Layout {
  return { ...layout, activityWidth: clampActivityWidth(width) }
}

export function setRightActivityWidth(layout: Layout, width: number): Layout {
  return { ...layout, rightActivityWidth: clampActivityWidth(width) }
}

/** 切侧边栏视图：点活动栏入口或切换按钮都是打开抽屉看那个列表，折叠着的顺手拉开 */
export function setSidebarView(layout: Layout, view: SidebarView): Layout {
  return { ...layout, sidebar: { ...layout.sidebar, view, collapsed: false } }
}

export function toggleSidebar(layout: Layout): Layout {
  return { ...layout, sidebar: { ...layout.sidebar, collapsed: !layout.sidebar.collapsed } }
}

export function setSidebarWidth(layout: Layout, width: number): Layout {
  return { ...layout, sidebar: { ...layout.sidebar, width: clampSidebarWidth(width) } }
}

/** 切右侧边栏视图：点右侧活动栏的图标就是把它拉开看那个视图 */
export function setRightSidebarView(layout: Layout, view: RightSidebarView): Layout {
  return withRightSidebar(layout, { view, collapsed: false })
}

export function toggleRightSidebar(layout: Layout): Layout {
  return withRightSidebar(layout, { ...layout.right, collapsed: !layout.right.collapsed })
}

export function setRightSidebarWidth(layout: Layout, width: number): Layout {
  return { ...layout, rightSidebarWidth: clampRightSidebarWidth(width) }
}

// ─── 持久化 ───────────────────────────────────────────────────

export function serializeLayout(layout: Layout): string {
  return JSON.stringify(layout)
}

/**
 * 认不出或坏了的整份回默认，不做迁移：没有人在用旧形态的布局，坏一个字段也不值得猜。
 */
export function deserializeLayout(raw: string | null): Layout {
  if (raw === null) return defaultLayout()
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return defaultLayout()
  }
  if (!isRecord(parsed)) return defaultLayout()
  // 按上下文分套存标签的那一版（有 contexts 字段）：没有人在用旧形态，整份回默认，不做迁移
  if ('contexts' in parsed) return defaultLayout()
  const pane = readPaneLayout(parsed.pane)
  if (pane === null) return defaultLayout()
  const right = readRightSidebar(parsed.right)
  const activityWidth =
    'activityWidth' in parsed && typeof parsed.activityWidth === 'number'
      ? clampActivityWidth(parsed.activityWidth)
      : ACTIVITY_DEFAULT_WIDTH
  const sidebar = 'sidebar' in parsed ? readSidebar(parsed.sidebar) : defaultSidebar()
  const rightActivityWidth =
    'rightActivityWidth' in parsed && typeof parsed.rightActivityWidth === 'number'
      ? clampActivityWidth(parsed.rightActivityWidth)
      : ACTIVITY_DEFAULT_WIDTH
  const rightSidebarWidth =
    'rightSidebarWidth' in parsed && typeof parsed.rightSidebarWidth === 'number'
      ? clampRightSidebarWidth(parsed.rightSidebarWidth)
      : RIGHT_SIDEBAR_DEFAULT_WIDTH
  return { pane, right, activityWidth, sidebar, rightActivityWidth, rightSidebarWidth }
}

/** 两个字段各认各的：坏一个回那一个的默认 */
function readRightSidebar(value: unknown): RightSidebarState {
  if (!isRecord(value)) return defaultRightSidebar()
  const view =
    typeof value.view === 'string' && (RIGHT_SIDEBAR_VIEWS as readonly string[]).includes(value.view)
      ? (value.view as RightSidebarView)
      : 'knowledge'
  return { view, collapsed: value.collapsed === true }
}

/** 三个字段各认各的：坏一个回那一个的默认，不连累别的 */
function readSidebar(value: unknown): SidebarState {
  if (typeof value !== 'object' || value === null) return defaultSidebar()
  const raw = value as { view?: unknown; collapsed?: unknown; width?: unknown }
  const fallback = defaultSidebar()
  return {
    view:
      typeof raw.view === 'string' && (SIDEBAR_VIEWS as readonly string[]).includes(raw.view)
        ? (raw.view as SidebarView)
        : fallback.view,
    collapsed: raw.collapsed === true,
    width: typeof raw.width === 'number' ? clampSidebarWidth(raw.width) : fallback.width,
  }
}

/**
 * 读窗口区。树要走一遍：每个节点恰好到一次、没有环、孩子都在表里、叶子 ≤ 4；
 * 标签表里的标签要被某个窗格引用，窗格里引到的标签要在表里，同一个标签只算第一次出现。
 * 任何一条不满足整个回默认——布局坏了宁可空着，也不画一棵半截的树。
 */
function readPaneLayout(value: unknown): PaneLayout | null {
  if (typeof value !== 'object' || value === null) return null
  const raw = value as { nodes?: unknown; rootId?: unknown; activePaneId?: unknown; tabs?: unknown }
  if (!isRecord(raw.nodes) || typeof raw.rootId !== 'string' || typeof raw.activePaneId !== 'string' || !isRecord(raw.tabs)) {
    return null
  }
  const nodes: Record<NodeId, SplitTreeNode> = {}
  for (const [id, candidate] of Object.entries(raw.nodes)) {
    const node = readNode(id, candidate)
    if (node === null) return null
    nodes[id] = node
  }
  const seen = new Set<NodeId>()
  const leaves: PaneId[] = []
  const walk = (id: NodeId): boolean => {
    if (seen.has(id)) return false
    const node = nodes[id]
    if (node === undefined) return false
    seen.add(id)
    if (isSplitNode(node)) return node.children.every(walk)
    leaves.push(node.id)
    return true
  }
  if (!walk(raw.rootId) || seen.size !== Object.keys(nodes).length) return null
  if (leaves.length > MAX_PANES || !leaves.includes(raw.activePaneId)) return null

  const tabs: Record<TabId, LayoutTab> = {}
  const referenced = new Set<TabId>()
  const normalized: Record<NodeId, SplitTreeNode> = {}
  for (const [id, node] of Object.entries(nodes)) {
    if (isSplitNode(node)) {
      normalized[id] = node
      continue
    }
    const kept: TabId[] = []
    for (const tabId of node.tabs) {
      const tab = readTab(raw.tabs[tabId], tabId)
      if (tab === null || referenced.has(tabId)) continue
      referenced.add(tabId)
      tabs[tabId] = tab
      kept.push(tabId)
    }
    const activeTabId =
      node.activeTabId !== null && kept.includes(node.activeTabId) ? node.activeTabId : (kept[kept.length - 1] ?? null)
    normalized[id] = { id: node.id, tabs: kept, activeTabId }
  }
  return { nodes: normalized, rootId: raw.rootId, activePaneId: raw.activePaneId, tabs }
}

function readNode(id: NodeId, value: unknown): SplitTreeNode | null {
  if (!isRecord(value)) return null
  if (value.id !== id) return null
  if (value.direction === 'row' || value.direction === 'column') {
    if (!Array.isArray(value.children) || value.children.length < 2) return null
    if (!value.children.every((child) => typeof child === 'string')) return null
    if (new Set(value.children).size !== value.children.length) return null
    if (!Array.isArray(value.sizes) || value.sizes.length !== value.children.length) return null
    if (!value.sizes.every((size) => typeof size === 'number')) return null
    return { id, direction: value.direction, children: [...value.children], sizes: normalizeSizes(value.sizes) }
  }
  if (!Array.isArray(value.tabs) || !value.tabs.every((tabId) => typeof tabId === 'string')) return null
  if (value.activeTabId !== null && typeof value.activeTabId !== 'string') return null
  return { id, tabs: [...value.tabs], activeTabId: value.activeTabId }
}

/**
 * 读一个标签。id 必须和标签表里的键一致：后面关标签、切标签、挪标签都是按 tab.id 去表里找，
 * 键与 id 对不上（手改坏的配置）就成一枚关不掉的标签，宁可丢掉它。
 */
function readTab(value: unknown, expectedId: TabId): LayoutTab | null {
  if (typeof value !== 'object' || value === null) return null
  const { id, kind, title } = value as { id?: unknown; kind?: unknown; title?: unknown }
  if (typeof id !== 'string' || typeof kind !== 'string' || typeof title !== 'string') return null
  if (id !== expectedId) return null
  if (!(TAB_KINDS as readonly string[]).includes(kind)) return null
  return { ...(value as LayoutTab), id, kind: kind as TabKind, title }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

// ─── 内部：树的改写 ────────────────────────────────────────────

/** 某个节点的父分割节点与它在 children 里的位置；根没有父 */
function parentOf(
  nodes: Record<NodeId, SplitTreeNode>,
  rootId: NodeId,
  id: NodeId,
): { node: SplitNode; index: number } | null {
  if (rootId === id) return null
  const walk = (current: NodeId): { node: SplitNode; index: number } | null => {
    const node = nodes[current]
    if (node === undefined || isPaneNode(node)) return null
    const index = node.children.indexOf(id)
    if (index >= 0) return { node, index }
    for (const child of node.children) {
      const hit = walk(child)
      if (hit !== null) return hit
    }
    return null
  }
  return walk(rootId)
}

/** 从表里挑一个没用过的 id：prefix 加从 1 起的序号 */
function nextId(nodes: Record<NodeId, SplitTreeNode>, prefix: string): string {
  let n = 1
  while (`${prefix}${n}` in nodes) n++
  return `${prefix}${n}`
}

function clampIndex(index: number, length: number): number {
  return Math.max(0, Math.min(index, length))
}

/** 从窗格里摘掉一个标签；摘空了就收起这个窗格（根窗格除外） */
function removeFromPane(layout: PaneLayout, paneId: PaneId, tabId: TabId): PaneLayout {
  const pane = paneNode(layout, paneId)
  if (pane === null) return layout
  const tabs = pane.tabs.filter((candidate) => candidate !== tabId)
  if (tabs.length === 0) return collapsePane(layout, paneId)
  const activeTabId = pane.activeTabId === tabId ? tabs[tabs.length - 1] : pane.activeTabId
  return { ...layout, nodes: { ...layout.nodes, [paneId]: { ...pane, tabs, activeTabId } } }
}

/**
 * 收起一个空窗格：从父分割节点里摘掉；父只剩一个孩子时父自己撤掉、孩子顶上去。
 * 焦点若在收起的窗格上，落到树上第一个窗格。
 */
function collapsePane(layout: PaneLayout, paneId: PaneId): PaneLayout {
  const parent = parentOf(layout.nodes, layout.rootId, paneId)
  if (parent === null) {
    // 根窗格不收起（总得有一块地方放东西）：只把它清空
    return { ...layout, nodes: { ...layout.nodes, [paneId]: { id: paneId, tabs: [], activeTabId: null } } }
  }
  const { node: parentNode } = parent
  const kept = parentNode.children
    .map((child, i) => ({ child, size: parentNode.sizes[i] ?? 0 }))
    .filter((entry) => entry.child !== paneId)
  const nodes: Record<NodeId, SplitTreeNode> = { ...layout.nodes }
  delete nodes[paneId]
  delete nodes[parentNode.id]
  let rootId = layout.rootId
  const grand = parentOf(layout.nodes, layout.rootId, parentNode.id)
  const replaceInGrand = (replacement: NodeId): void => {
    if (grand === null) rootId = replacement
    else nodes[grand.node.id] = { ...grand.node, children: grand.node.children.map((c) => (c === parentNode.id ? replacement : c)) }
  }
  if (kept.length === 1) {
    replaceInGrand(kept[0].child)
  } else {
    const split: SplitNode = {
      ...parentNode,
      children: kept.map((entry) => entry.child),
      sizes: normalizeSizes(kept.map((entry) => entry.size)),
    }
    nodes[split.id] = split
    replaceInGrand(split.id)
  }
  const next: PaneLayout = { ...layout, nodes, rootId }
  if (layout.activePaneId !== paneId) return next
  const first = paneIds(next)[0]
  return first === undefined ? next : { ...next, activePaneId: first }
}

/**
 * 把一组比例归一到和为 1，每项不低于 PANE_MIN_SIZE：坏值按平均；低于下限的抬到下限，
 * 多出来的从高于下限的那几份里按比例扣；最后把四舍五入的误差塞给最大的那份。
 */
export function normalizeSizes(sizes: number[]): number[] {
  const n = sizes.length
  if (n === 0) return []
  const raw = sizes.map((size) => (Number.isFinite(size) && size > 0 ? size : 1 / n))
  const total = raw.reduce((a, b) => a + b, 0)
  let result = raw.map((size) => size / total)
  for (let round = 0; round < 2; round++) {
    const deficit = result.filter((size) => size < PANE_MIN_SIZE).reduce((a, size) => a + (PANE_MIN_SIZE - size), 0)
    if (deficit === 0) break
    result = result.map((size) => Math.max(PANE_MIN_SIZE, size))
    const donors = result.map((size, i) => ({ size, i })).filter((entry) => entry.size > PANE_MIN_SIZE)
    const donorTotal = donors.reduce((a, entry) => a + entry.size, 0)
    for (const { size, i } of donors) result[i] = size - deficit * (size / donorTotal)
  }
  const rounded = result.map((size) => Math.round(size * 1000) / 1000)
  const largest = rounded.indexOf(Math.max(...rounded))
  const remainder = 1 - rounded.reduce((a, b) => a + b, 0)
  rounded[largest] = Math.round((rounded[largest] + remainder) * 1000) / 1000
  return rounded
}
