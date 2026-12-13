/**
 * 分区布局的纯模型 —— 分割树 + 纯函数
 *
 * 整个应用就是最多 4 个区（叶子），区与区完全等价：没有主区、没有停靠区、没有固定
 * 外壳。区之间可以横向也纵向切分，所以模型是一棵分割树而不是一条竖直车道。
 *
 * ```
 * split(row, [pane A, split(column, [pane B, pane C])])
 * ```
 *
 * 标签全局唯一（同一个标签不能同时出现在两个区）：搬动、拆分都是「先摘再插」。
 * 区被搬空就塌缩——父 split 只剩一个孩子时用那个孩子顶替它。
 *
 * 全部变更都是「布局进、布局出」，界面只负责画和转事件，规则靠单测钉住。
 */

/** 区数上限：再多每块地都太小，看不清 */
export const MAX_PANES = 4

/** 切分方向：row = 左右并排，column = 上下堆叠 */
export type SplitDirection = 'row' | 'column'

/** 标签种类：固定枚举，用户只能搬位置、开关，不能凭空造内容 */
export type TabKind =
  | 'chat'
  | 'assistant'
  | 'note'
  | 'code'
  | 'terminal'
  | 'tasks'
  | 'approval'
  | 'outline'
  | 'properties'
  | 'diff'
  | 'files'
  | 'sessions'
  | 'documents'
  | 'settings'

export const TAB_KINDS: readonly TabKind[] = [
  'chat',
  'assistant',
  'note',
  'code',
  'terminal',
  'tasks',
  'approval',
  'outline',
  'properties',
  'diff',
  'files',
  'sessions',
  'documents',
  'settings',
]

export interface LayoutTab {
  /** 全局唯一：单例面板用种类名，文档用 docId，代码用文件路径 */
  id: string
  kind: TabKind
  /** 标签上显示的名字 */
  title: string
  /** 笔记标签：文档 id 与它所在的工作空间 */
  documentId?: string
  workspace?: string
  /** 代码标签：磁盘上的路径 */
  filePath?: string
}

export interface Pane {
  id: string
  tabs: LayoutTab[]
  activeTabId: string | null
}

export interface PaneNode {
  type: 'pane'
  pane: Pane
}

export interface SplitNode {
  type: 'split'
  id: string
  direction: SplitDirection
  children: LayoutNode[]
  /** 与 children 等长的高度/宽度百分比，和为 100 */
  sizes: number[]
}

export type LayoutNode = PaneNode | SplitNode

// ─── 单例标签 ─────────────────────────────────────────────────

export const CHAT_TAB: LayoutTab = { id: 'chat', kind: 'chat', title: '会话' }
export const FILES_TAB: LayoutTab = { id: 'files', kind: 'files', title: '文件' }

/** 默认布局：左边会话、右边文件，新用户一眼知道东西在哪 */
export function defaultLayout(): LayoutNode {
  return {
    type: 'split',
    id: 's1',
    direction: 'row',
    sizes: [55, 45],
    children: [
      { type: 'pane', pane: { id: 'p1', tabs: [CHAT_TAB], activeTabId: CHAT_TAB.id } },
      { type: 'pane', pane: { id: 'p2', tabs: [FILES_TAB], activeTabId: FILES_TAB.id } },
    ],
  }
}

// ─── 查询 ─────────────────────────────────────────────────────

export function panesOf(node: LayoutNode): Pane[] {
  if (node.type === 'pane') return [node.pane]
  return node.children.flatMap(panesOf)
}

export function leafCount(node: LayoutNode): number {
  return panesOf(node).length
}

export function findPane(node: LayoutNode, paneId: string): Pane | null {
  return panesOf(node).find((pane) => pane.id === paneId) ?? null
}

/** 标签在哪个区（同一标签只在一处，所以给第一个就够） */
export function findTabPane(node: LayoutNode, tabId: string): Pane | null {
  return panesOf(node).find((pane) => pane.tabs.some((tab) => tab.id === tabId)) ?? null
}

export function findTab(node: LayoutNode, tabId: string): LayoutTab | null {
  for (const pane of panesOf(node)) {
    const tab = pane.tabs.find((candidate) => candidate.id === tabId)
    if (tab) return tab
  }
  return null
}

// ─── 变更 ─────────────────────────────────────────────────────

/** 每个区至少 1%，总和归一到 100（取整误差补给最后一个） */
function normalizeSizes(sizes: number[]): number[] {
  if (sizes.length === 0) return sizes
  const safe = sizes.map((size) => (Number.isFinite(size) && size > 0 ? size : 100 / sizes.length))
  const total = safe.reduce((sum, size) => sum + size, 0)
  const rounded = safe.map((size) => Math.round((size / total) * 1000) / 10)
  const drift = 100 - rounded.reduce((sum, size) => sum + size, 0)
  rounded[rounded.length - 1] = Math.round((rounded[rounded.length - 1] + drift) * 10) / 10
  return rounded
}

function maxPaneIndex(node: LayoutNode): number {
  return panesOf(node).reduce((max, pane) => {
    const matched = /^p(\d+)$/.exec(pane.id)
    return matched ? Math.max(max, Number(matched[1])) : max
  }, 0)
}

function maxSplitIndex(node: LayoutNode): number {
  if (node.type === 'pane') return 0
  const own = Number(/^s(\d+)$/.exec(node.id)?.[1] ?? 0)
  return node.children.reduce((max, child) => Math.max(max, maxSplitIndex(child)), own)
}

function nextPaneId(node: LayoutNode): string {
  return `p${maxPaneIndex(node) + 1}`
}

function nextSplitId(node: LayoutNode): string {
  return `s${maxSplitIndex(node) + 1}`
}

/** 改一个区（找不到就原样返回） */
function updatePane(
  node: LayoutNode,
  paneId: string,
  change: (pane: Pane) => Pane,
): LayoutNode {
  if (node.type === 'pane') {
    return node.pane.id === paneId ? { type: 'pane', pane: change(node.pane) } : node
  }
  const children = node.children.map((child) => updatePane(child, paneId, change))
  const changed = children.some((child, index) => child !== node.children[index])
  return changed ? { ...node, children } : node
}

/** 摘掉一个区；父 split 只剩一个孩子就折叠成那个孩子，全没了返回 null */
function removePane(node: LayoutNode, paneId: string): LayoutNode | null {
  if (node.type === 'pane') return node.pane.id === paneId ? null : node
  const children: LayoutNode[] = []
  const sizes: number[] = []
  node.children.forEach((child, index) => {
    const next = removePane(child, paneId)
    if (next === null) return
    children.push(next)
    sizes.push(node.sizes[index] ?? 100 / node.children.length)
  })
  if (children.length === 0) return null
  if (children.length === 1) return children[0]
  return { ...node, children, sizes: normalizeSizes(sizes) }
}

/** 在某个区的位置上切出新的一格，把新区插在它后面 */
function insertSibling(
  node: LayoutNode,
  paneId: string,
  direction: SplitDirection,
  pane: Pane,
  placement: 'after' | 'before',
): LayoutNode | null {
  if (node.type === 'pane') {
    if (node.pane.id !== paneId) return null
    const created: PaneNode = { type: 'pane', pane }
    const children = placement === 'after' ? [node, created] : [created, node]
    return {
      type: 'split',
      id: nextSplitId(node),
      direction,
      children,
      sizes: [50, 50],
    }
  }
  const index = node.children.findIndex((child) => findPane(child, paneId) !== null)
  if (index < 0) return null
  // 同一个方向：并进这一层，而不是套一层没必要的嵌套
  if (node.direction === direction) {
    const children = [...node.children]
    children.splice(placement === 'after' ? index + 1 : index, 0, { type: 'pane', pane })
    const sizes = [...node.sizes]
    const half = (sizes[index] ?? 100 / node.children.length) / 2
    sizes[index] = half
    sizes.splice(placement === 'after' ? index + 1 : index, 0, half)
    return { ...node, children, sizes: normalizeSizes(sizes) }
  }
  const replaced = insertSibling(node.children[index], paneId, direction, pane, placement)
  if (replaced === null) return null
  const children = node.children.map((child, at) => (at === index ? replaced : child))
  return { ...node, children }
}

/**
 * 拖到某个区的边缘：在那个方向上切一刀，新区插在它后面。
 * 到上限就不动（返回同一份布局）；给了 tabId 就把那个标签搬进新区。
 */
export function splitPane(
  layout: LayoutNode,
  paneId: string,
  direction: SplitDirection,
  tabId?: string,
  placement: 'after' | 'before' = 'after',
): LayoutNode {
  if (leafCount(layout) >= MAX_PANES) return layout
  if (findPane(layout, paneId) === null) return layout
  const pane: Pane = { id: nextPaneId(layout), tabs: [], activeTabId: null }
  const inserted = insertSibling(layout, paneId, direction, pane, placement)
  if (inserted === null) return layout
  return tabId === undefined ? inserted : moveTab(inserted, tabId, pane.id)
}

/**
 * 把标签搬到另一个区（拖进已有区 = 合并）。源区被搬空就拆掉它，
 * 同一标签始终只在一个区里。
 */
export function moveTab(
  layout: LayoutNode,
  tabId: string,
  targetPaneId: string,
  index?: number,
): LayoutNode {
  const source = findTabPane(layout, tabId)
  if (source === null) return layout
  const tab = source.tabs.find((candidate) => candidate.id === tabId)
  if (tab === undefined) return layout
  if (findPane(layout, targetPaneId) === null) return layout

  // 区内重排：只动这一个区
  if (source.id === targetPaneId) {
    return updatePane(layout, targetPaneId, (pane) => {
      const tabs = pane.tabs.filter((candidate) => candidate.id !== tabId)
      tabs.splice(clampIndex(index, tabs.length), 0, tab)
      return { ...pane, tabs, activeTabId: tabId }
    })
  }

  let next = updatePane(layout, source.id, (pane) => {
    const tabs = pane.tabs.filter((candidate) => candidate.id !== tabId)
    const activeTabId =
      pane.activeTabId === tabId ? (tabs[tabs.length - 1]?.id ?? null) : pane.activeTabId
    return { ...pane, tabs, activeTabId }
  })
  const sourceAfter = findPane(next, source.id)
  if (sourceAfter !== null && sourceAfter.tabs.length === 0 && leafCount(next) > 1) {
    next = removePane(next, source.id) ?? next
  }
  return updatePane(next, targetPaneId, (pane) => {
    const tabs = pane.tabs.filter((candidate) => candidate.id !== tabId)
    tabs.splice(clampIndex(index, tabs.length), 0, tab)
    return { ...pane, tabs, activeTabId: tabId }
  })
}

function clampIndex(index: number | undefined, length: number): number {
  if (index === undefined || !Number.isFinite(index)) return length
  return Math.min(Math.max(0, index), length)
}

/** 关掉一个标签；区被关空就拆掉它（只剩一个区时留一个空区，界面画「拖一个标签到这里」） */
export function closeTab(layout: LayoutNode, tabId: string): LayoutNode {
  const source = findTabPane(layout, tabId)
  if (source === null) return layout
  const next = updatePane(layout, source.id, (pane) => {
    const tabs = pane.tabs.filter((candidate) => candidate.id !== tabId)
    const activeTabId =
      pane.activeTabId === tabId ? (tabs[tabs.length - 1]?.id ?? null) : pane.activeTabId
    return { ...pane, tabs, activeTabId }
  })
  const sourceAfter = findPane(next, source.id)
  if (sourceAfter !== null && sourceAfter.tabs.length === 0 && leafCount(next) > 1) {
    return removePane(next, source.id) ?? next
  }
  return next
}

/** 选中一个标签（切标签） */
export function focusTab(layout: LayoutNode, paneId: string, tabId: string): LayoutNode {
  return updatePane(layout, paneId, (pane) =>
    pane.tabs.some((tab) => tab.id === tabId) ? { ...pane, activeTabId: tabId } : pane,
  )
}

/**
 * 开一个标签：已经在某个区里就切过去（同一标签只在一处），否则放进指定区（缺省第一个区）。
 */
export function openTab(layout: LayoutNode, tab: LayoutTab, paneId?: string): LayoutNode {
  const existing = findTabPane(layout, tab.id)
  if (existing !== null) return focusTab(layout, existing.id, tab.id)
  const target = paneId !== undefined ? findPane(layout, paneId) : (panesOf(layout)[0] ?? null)
  if (target === null) return layout
  return updatePane(layout, target.id, (pane) => ({
    ...pane,
    tabs: [...pane.tabs, tab],
    activeTabId: tab.id,
  }))
}

/** 改标签标题（文档标题编辑后同步到标签上） */
export function retitleTab(layout: LayoutNode, tabId: string, title: string): LayoutNode {
  const source = findTabPane(layout, tabId)
  if (source === null) return layout
  return updatePane(layout, source.id, (pane) => ({
    ...pane,
    tabs: pane.tabs.map((tab) => (tab.id === tabId ? { ...tab, title } : tab)),
  }))
}

/** 关掉一个工作空间下的全部标签（工作空间关了，那些标签也打不开了） */
export function closeTabsOfWorkspace(layout: LayoutNode, workspace: string): LayoutNode {
  let next = layout
  for (const pane of panesOf(layout)) {
    for (const tab of pane.tabs) {
      if (tab.workspace === workspace) next = closeTab(next, tab.id)
    }
  }
  return next
}

/** 拖分隔条改了某一层的比例 */
export function resizeSplit(layout: LayoutNode, splitId: string, sizes: number[]): LayoutNode {
  if (layout.type === 'pane') return layout
  if (layout.id === splitId) {
    if (sizes.length !== layout.children.length) return layout
    return { ...layout, sizes: normalizeSizes(sizes) }
  }
  const children = layout.children.map((child) => resizeSplit(child, splitId, sizes))
  const changed = children.some((child, index) => child !== layout.children[index])
  return changed ? { ...layout, children } : layout
}

// ─── 序列化 ───────────────────────────────────────────────────

export function serializeLayout(layout: LayoutNode): string {
  return JSON.stringify(layout)
}

/**
 * 反序列化：坏数据不许把界面带崩——未知标签种类丢掉、重复标签只留第一次出现的、
 * 区数超上限或形状不对一律退回默认布局。
 */
export function deserializeLayout(raw: string | null): LayoutNode {
  if (raw === null) return defaultLayout()
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return defaultLayout()
  }
  const seenTabs = new Set<string>()
  const pane = readNode(parsed, seenTabs)
  if (pane === null) return defaultLayout()
  if (leafCount(pane) > MAX_PANES) return defaultLayout()
  if (leafCount(pane) === 0) return defaultLayout()
  return pane
}

function readNode(value: unknown, seenTabs: Set<string>): LayoutNode | null {
  if (typeof value !== 'object' || value === null || !('type' in value)) return null
  if (value.type === 'pane') {
    if (!('pane' in value)) return null
    const read = readPane(value.pane, seenTabs)
    return read === null ? null : { type: 'pane', pane: read }
  }
  if (value.type !== 'split' || !('children' in value) || !Array.isArray(value.children)) return null
  const direction = 'direction' in value && (value.direction === 'row' || value.direction === 'column')
    ? value.direction
    : 'row'
  const id = 'id' in value && typeof value.id === 'string' && value.id !== '' ? value.id : 's1'
  const children: LayoutNode[] = []
  for (const child of value.children) {
    const read = readNode(child, seenTabs)
    if (read !== null) children.push(read)
  }
  if (children.length === 0) return null
  if (children.length === 1) return children[0]
  const sizes =
    'sizes' in value && Array.isArray(value.sizes) && value.sizes.length === children.length
      ? normalizeSizes(value.sizes.map((size) => (typeof size === 'number' ? size : 0)))
      : normalizeSizes(children.map(() => 100 / children.length))
  return { type: 'split', id, direction, children, sizes }
}

function readPane(value: unknown, seenTabs: Set<string>): Pane | null {
  if (typeof value !== 'object' || value === null) return null
  const id = 'id' in value && typeof value.id === 'string' && value.id !== '' ? value.id : 'p1'
  const tabs: LayoutTab[] = []
  if ('tabs' in value && Array.isArray(value.tabs)) {
    for (const candidate of value.tabs) {
      const tab = readTab(candidate, seenTabs)
      if (tab !== null) tabs.push(tab)
    }
  }
  const activeCandidate = 'activeTabId' in value ? value.activeTabId : null
  const activeTabId =
    typeof activeCandidate === 'string' && tabs.some((tab) => tab.id === activeCandidate)
      ? activeCandidate
      : (tabs[0]?.id ?? null)
  return { id, tabs, activeTabId }
}

function readTab(value: unknown, seenTabs: Set<string>): LayoutTab | null {
  if (typeof value !== 'object' || value === null) return null
  if (!('id' in value) || typeof value.id !== 'string' || value.id === '') return null
  if (!('kind' in value) || !isTabKind(value.kind)) return null
  if (seenTabs.has(value.id)) return null
  seenTabs.add(value.id)
  const title = 'title' in value && typeof value.title === 'string' ? value.title : value.kind
  const tab: LayoutTab = { id: value.id, kind: value.kind, title }
  if ('documentId' in value && typeof value.documentId === 'string') tab.documentId = value.documentId
  if ('workspace' in value && typeof value.workspace === 'string') tab.workspace = value.workspace
  if ('filePath' in value && typeof value.filePath === 'string') tab.filePath = value.filePath
  return tab
}

function isTabKind(value: unknown): value is TabKind {
  return typeof value === 'string' && (TAB_KINDS as readonly string[]).includes(value)
}
