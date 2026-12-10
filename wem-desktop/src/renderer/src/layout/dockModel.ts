/**
 * 右侧标签区的纯模型
 *
 * 区（region）纵向排列，最多四个；标签类型是固定枚举——用户只能搬位置，不能新建。
 * 搬动、拆区、收起都在这里算出一份新布局，组件只管画：这样「上限四个」「拖走最后
 * 一个标签就收起」这类规则能被单测钉住，不用点界面去验。
 *
 * 布局是可以整体序列化的纯数据（区数、每区高度、宽度、折叠状态），主进程存一份，
 * 重启原样恢复。
 */

/** 标签类型：固定枚举（docs/06-clients/desktop/01-architecture.md 三、界面布局） */
export const DOCK_TABS = [
  'approval',
  'question',
  'roster',
  'tasks',
  'terminal',
  'outline',
  'backlinks',
  'properties',
  'diff',
  'plugin',
] as const
export type DockTab = (typeof DOCK_TABS)[number]

export const DOCK_TAB_LABELS: Record<DockTab, string> = {
  approval: '审批',
  question: '提问',
  roster: '名册',
  tasks: '任务',
  terminal: '终端',
  outline: '大纲',
  backlinks: '反链',
  properties: '属性',
  diff: 'diff',
  plugin: '插件面板',
}

/** 区数上限：再多每个区只剩几行，看不清（文档里写死的约束） */
export const MAX_REGIONS = 4
/** 右栏宽度占窗口的百分比边界：太窄只剩图标，太宽把工作区挤没 */
export const MIN_DOCK_WIDTH = 14
export const MAX_DOCK_WIDTH = 45
/** 单区最小高度（百分比）：再小连标签条都放不下 */
export const MIN_REGION_HEIGHT = 6

export interface DockRegion {
  id: string
  /** 本区有哪些标签，顺序即显示顺序 */
  tabs: DockTab[]
  /** 本区选中的标签；空区为 null */
  activeTab: DockTab | null
  /** 本区高度占右栏的百分比；同一份布局里各区之和为 100 */
  size: number
}

export interface DockLayout {
  regions: DockRegion[]
  /** 右栏整体宽度（占窗口百分比） */
  width: number
  /** 右栏整体收起（专注模式） */
  collapsed: boolean
}

/** 默认：一个区装全部标签，选中「审批」——拆区由用户自己拖出来 */
export function defaultDockLayout(): DockLayout {
  return {
    regions: [{ id: 'r1', tabs: [...DOCK_TABS], activeTab: 'approval', size: 100 }],
    width: 26,
    collapsed: false,
  }
}

// ─── 变更（纯函数：布局进，布局出）────────────────────────────

/** 把标签从所有区里摘掉（同一标签只能出现在一个区）；空掉的区不在这里处理 */
function dropTab(regions: DockRegion[], tab: DockTab): DockRegion[] {
  return regions.map((region) => {
    if (!region.tabs.includes(tab)) return region
    const tabs = region.tabs.filter((candidate) => candidate !== tab)
    const activeTab =
      region.activeTab === tab ? (tabs[tabs.length - 1] ?? null) : region.activeTab
    return { ...region, tabs, activeTab }
  })
}

/** 高度归一：每区至少 MIN_REGION_HEIGHT，总和 100（取整误差补给最后一个区） */
function normalizeSizes(regions: DockRegion[]): DockRegion[] {
  if (regions.length === 0) return regions
  const clamped = regions.map((region) => ({
    ...region,
    size: Number.isFinite(region.size) ? Math.max(MIN_REGION_HEIGHT, region.size) : 100 / regions.length,
  }))
  const total = clamped.reduce((sum, region) => sum + region.size, 0)
  const scaled = clamped.map((region) => ({ ...region, size: (region.size / total) * 100 }))
  const rounded = scaled.map((region) => ({ ...region, size: Math.round(region.size * 10) / 10 }))
  const drift = 100 - rounded.reduce((sum, region) => sum + region.size, 0)
  const last = rounded[rounded.length - 1]
  rounded[rounded.length - 1] = { ...last, size: Math.round((last.size + drift) * 10) / 10 }
  return rounded
}

/** 未被占用的区 id（r1、r2……取最小的空号，布局重启后仍稳定） */
function nextRegionId(regions: DockRegion[]): string {
  const used = new Set(regions.map((region) => region.id))
  for (let index = 1; index <= MAX_REGIONS + 1; index++) {
    const id = `r${index}`
    if (!used.has(id)) return id
  }
  return `r${used.size + 1}`
}

/** 区内建一个新区，插在原区下面；到上限就不动（返回同一份布局） */
export function splitRegion(layout: DockLayout, tab: DockTab, fromRegionId: string): DockLayout {
  if (layout.regions.length >= MAX_REGIONS) return layout
  const fromIndex = layout.regions.findIndex((region) => region.id === fromRegionId)
  if (fromIndex < 0) return layout

  const dropped = dropTab(layout.regions, tab)
  // 摘掉之后只剩一个空区（那个标签独自占着唯一的区）：没地方可拆
  if (dropped.every((region) => region.tabs.length === 0)) return layout

  // 原区可能因为被摘空而消失：新区插在它原来的位置
  const fromStillThere = dropped.some((region) => region.id === fromRegionId)
  const anchorIndex = fromStillThere
    ? dropped.findIndex((region) => region.id === fromRegionId)
    : Math.max(0, dropped.length - 1)
  const anchor = dropped[anchorIndex]
  const created: DockRegion = {
    id: nextRegionId(dropped),
    tabs: [tab],
    activeTab: tab,
    size: Math.max(MIN_REGION_HEIGHT, anchor.size / 2),
  }
  const regions = dropped.map((region) =>
    region.id === anchor.id ? { ...region, size: Math.max(MIN_REGION_HEIGHT, region.size - created.size) } : region,
  )
  regions.splice(anchorIndex + 1, 0, created)
  return { ...layout, regions: normalizeSizes(regions.filter((region) => region.tabs.length > 0)) }
}

/**
 * 把标签搬到另一个区（拖到已有区 = 合并）。源区被搬空就自动收起，
 * 它的高度并给相邻区；同一标签始终只在一个区里。
 */
export function moveTab(layout: DockLayout, tab: DockTab, toRegionId: string): DockLayout {
  const target = layout.regions.find((region) => region.id === toRegionId)
  if (target === undefined) return layout
  const dropped = dropTab(layout.regions, tab)
  const regions = dropped
    .map((region) =>
      region.id === toRegionId ? { ...region, tabs: [...region.tabs, tab], activeTab: tab } : region,
    )
    .filter((region) => region.tabs.length > 0)
  if (regions.length === 0) return layout
  return { ...layout, regions: normalizeSizes(regions) }
}

/** 切区内的选中标签 */
export function selectTab(layout: DockLayout, regionId: string, tab: DockTab): DockLayout {
  return {
    ...layout,
    regions: layout.regions.map((region) =>
      region.id === regionId && region.tabs.includes(tab) ? { ...region, activeTab: tab } : region,
    ),
  }
}

/** 拖分隔条改了某区高度：只记数值，归一交给 normalizeSizes */
export function setRegionSize(layout: DockLayout, regionId: string, size: number): DockLayout {
  if (!Number.isFinite(size)) return layout
  return {
    ...layout,
    regions: normalizeSizes(
      layout.regions.map((region) => (region.id === regionId ? { ...region, size } : region)),
    ),
  }
}

/** 右栏宽度（占窗口百分比） */
export function setDockWidth(layout: DockLayout, width: number): DockLayout {
  if (!Number.isFinite(width)) return layout
  const clamped = Math.min(MAX_DOCK_WIDTH, Math.max(MIN_DOCK_WIDTH, width))
  return { ...layout, width: Math.round(clamped * 10) / 10 }
}

/** 右栏整体收起 / 展开 */
export function setDockCollapsed(layout: DockLayout, collapsed: boolean): DockLayout {
  return { ...layout, collapsed }
}

// ─── 序列化（主进程存的就是这一段）────────────────────────────

export function serializeDockLayout(layout: DockLayout): string {
  return JSON.stringify(layout)
}

/**
 * 反序列化：坏数据不许把界面带崩，一律退回到能用的形状。
 * 未知标签丢掉、重复标签只留第一次出现的、区数截到上限、高度归一。
 */
export function deserializeDockLayout(raw: string | null): DockLayout {
  if (raw === null) return defaultDockLayout()
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return defaultDockLayout()
  }
  return readLayout(parsed)
}

function readLayout(parsed: unknown): DockLayout {
  if (typeof parsed !== 'object' || parsed === null || !('regions' in parsed)) return defaultDockLayout()
  if (!Array.isArray(parsed.regions)) return defaultDockLayout()

  const seen = new Set<DockTab>()
  const regions: DockRegion[] = []
  for (const candidate of parsed.regions.slice(0, MAX_REGIONS)) {
    if (typeof candidate !== 'object' || candidate === null) continue
    const id =
      'id' in candidate && typeof candidate.id === 'string' && candidate.id !== ''
        ? candidate.id
        : `r${regions.length + 1}`
    const tabs: DockTab[] = []
    if ('tabs' in candidate && Array.isArray(candidate.tabs)) {
      for (const tab of candidate.tabs) {
        if (!isDockTab(tab) || seen.has(tab)) continue
        seen.add(tab)
        tabs.push(tab)
      }
    }
    const activeCandidate = 'activeTab' in candidate ? candidate.activeTab : null
    const activeTab = isDockTab(activeCandidate) && tabs.includes(activeCandidate)
      ? activeCandidate
      : (tabs[0] ?? null)
    const size =
      'size' in candidate && typeof candidate.size === 'number' && Number.isFinite(candidate.size)
        ? candidate.size
        : 100 / Math.max(1, parsed.regions.length)
    regions.push({ id, tabs, activeTab, size })
  }

  if (regions.length === 0) return defaultDockLayout()
  const width =
    'width' in parsed && typeof parsed.width === 'number' && Number.isFinite(parsed.width)
      ? Math.min(MAX_DOCK_WIDTH, Math.max(MIN_DOCK_WIDTH, parsed.width))
      : defaultDockLayout().width
  const collapsed = 'collapsed' in parsed && parsed.collapsed === true
  return { regions: normalizeSizes(regions), width, collapsed }
}

function isDockTab(value: unknown): value is DockTab {
  return typeof value === 'string' && (DOCK_TABS as readonly string[]).includes(value)
}
