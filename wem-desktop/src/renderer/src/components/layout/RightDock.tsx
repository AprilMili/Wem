/**
 * RightDock — 右侧标签区（最多四个区）
 *
 * 区纵向排列，高度可拖；每个区的标签来自固定枚举，用户只能搬位置。拖动用原生
 * HTML5 drag：只有「放进本区（合并）」与「放到下沿（拆新区）」两种落点，一个
 * dnd 库不值当。规则（上限四个、搬空即收起、同一标签只在一处）全在
 * layout/dockModel.ts 里，这里只负责画和转事件。
 */

import { Fragment, useState } from 'react'
import { Panel, PanelGroup, PanelResizeHandle } from 'react-resizable-panels'
import { ChevronLeft, ChevronsLeft, RotateCcw } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'
import { BacklinksPanel } from '@/components/editor/dock/BacklinksPanel'
import { OutlinePanel } from '@/components/editor/dock/OutlinePanel'
import { PropertiesPanel } from '@/components/editor/dock/PropertiesPanel'
import {
  DOCK_TAB_LABELS,
  MAX_REGIONS,
  MIN_REGION_HEIGHT,
  type DockRegion,
  type DockTab,
} from '@/layout/dockModel'
import { useDockStore } from '@/layout/dockStore'

/** 拖动的数据类型：只认自家标签，外部拖入（文件等）一律不接 */
const DOCK_DRAG_TYPE = 'application/x-wem-dock-tab'
/** 距下沿这么近就算「拆新区」：比标签条高一点，手稳得住 */
const SPLIT_ZONE_PX = 28

type DropHint = 'merge' | 'split' | null

export function RightDock() {
  const layout = useDockStore((s) => s.layout)
  const applySizes = useDockStore((s) => s.applySizes)
  const toggleCollapsed = useDockStore((s) => s.toggleCollapsed)
  const resetLayout = useDockStore((s) => s.resetLayout)

  return (
    <div className="flex h-full min-w-0 flex-col border-l border-border bg-background">
      <div className="flex shrink-0 items-center gap-1 border-b border-border px-2 py-1">
        <span className="text-[11px] font-medium text-muted-foreground">
          右栏 · {layout.regions.length}/{MAX_REGIONS}
        </span>
        <div className="flex-1" />
        <button
          onClick={resetLayout}
          title="恢复默认布局"
          className="w-6 h-6 flex items-center justify-center rounded text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
        >
          <RotateCcw className="h-3 w-3" />
        </button>
        <button
          onClick={toggleCollapsed}
          title="收起右栏（专注模式）"
          className="w-6 h-6 flex items-center justify-center rounded text-muted-foreground hover:bg-accent/40 hover:text-foreground cursor-pointer"
        >
          <ChevronsLeft className="h-3.5 w-3.5" />
        </button>
      </div>

      <PanelGroup
        direction="vertical"
        id="wem-dock-regions"
        className="flex-1"
        onLayout={(sizes) => applySizes(sizes)}
      >
        {layout.regions.map((region, index) => (
          <Fragment key={region.id}>
            {index > 0 && (
              <PanelResizeHandle className="h-1 shrink-0 bg-border/60 hover:bg-primary/40 data-[resize-handle-state=drag]:bg-primary/60" />
            )}
            <Panel
              id={region.id}
              order={index}
              defaultSize={region.size}
              minSize={MIN_REGION_HEIGHT}
              className="min-h-0"
            >
              <RegionView region={region} />
            </Panel>
          </Fragment>
        ))}
      </PanelGroup>
    </div>
  )
}

/** 右栏收起后留在界面上的窄条：点一下回到展开状态 */
export function RightDockRail() {
  const toggleCollapsed = useDockStore((s) => s.toggleCollapsed)
  return (
    <button
      onClick={toggleCollapsed}
      title="展开右栏"
      className="flex h-full w-7 shrink-0 flex-col items-center gap-2 border-l border-border bg-muted/20 pt-2 text-muted-foreground hover:bg-accent/30 hover:text-foreground cursor-pointer"
    >
      <ChevronLeft className="h-3.5 w-3.5" />
      <span className="text-[10px] [writing-mode:vertical-rl]">右栏</span>
    </button>
  )
}

function RegionView({ region }: { region: DockRegion }) {
  const selectTab = useDockStore((s) => s.selectTab)
  const dropTab = useDockStore((s) => s.dropTab)
  const splitAtRegion = useDockStore((s) => s.splitAtRegion)
  const [hint, setHint] = useState<DropHint>(null)

  /** 拖动读标签：只认自家类型，别的拖入（文件、链接）返回 null */
  const draggedTab = (event: React.DragEvent): DockTab | null => {
    const raw = event.dataTransfer.getData(DOCK_DRAG_TYPE)
    return raw === '' ? null : (raw as DockTab)
  }

  const onDragOver = (event: React.DragEvent<HTMLDivElement>): void => {
    // 不 preventDefault，drop 根本不会触发（浏览器默认拒绝放置）
    event.preventDefault()
    event.dataTransfer.dropEffect = 'move'
    const rect = event.currentTarget.getBoundingClientRect()
    setHint(event.clientY > rect.bottom - SPLIT_ZONE_PX ? 'split' : 'merge')
  }

  const onDrop = (event: React.DragEvent<HTMLDivElement>): void => {
    event.preventDefault()
    const tab = draggedTab(event)
    const where = hint
    setHint(null)
    if (tab === null) return
    if (where === 'split') splitAtRegion(tab, region.id)
    else dropTab(tab, region.id)
  }

  const empty = region.tabs.length === 0

  return (
    <div
      onDragOver={onDragOver}
      onDragLeave={() => setHint(null)}
      onDrop={onDrop}
      className={`relative flex h-full min-h-0 flex-col ${
        hint === 'merge' ? 'ring-2 ring-inset ring-primary/60' : ''
      }`}
    >
      <div className="flex shrink-0 items-stretch gap-0.5 overflow-x-auto border-b border-border/60 bg-muted/20 px-1 py-0.5">
        {region.tabs.map((tab) => {
          const active = tab === region.activeTab
          return (
            <button
              key={tab}
              draggable
              onDragStart={(event) => {
                event.dataTransfer.setData(DOCK_DRAG_TYPE, tab)
                event.dataTransfer.effectAllowed = 'move'
              }}
              onClick={() => selectTab(region.id, tab)}
              className={`shrink-0 rounded px-1.5 py-0.5 text-[11px] cursor-grab active:cursor-grabbing ${
                active
                  ? 'bg-background text-foreground shadow-sm'
                  : 'text-muted-foreground hover:bg-accent/40'
              }`}
              title={`${DOCK_TAB_LABELS[tab]}（拖到别处可以搬家）`}
            >
              {DOCK_TAB_LABELS[tab]}
            </button>
          )
        })}
        {empty && <span className="px-1 py-0.5 text-[11px] text-muted-foreground">空区</span>}
      </div>

      {empty ? (
        <div className="flex flex-1 items-center justify-center p-3">
          <div className="w-full rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground">
            拖一个标签到这里
          </div>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto p-2">
          <TabBody tab={region.activeTab} />
        </div>
      )}

      {hint === 'split' && (
        <div className="pointer-events-none absolute inset-x-0 bottom-0 flex h-6 items-center justify-center bg-primary/15 text-[10px] text-primary">
          松手在此区下面拆出新区
        </div>
      )}
    </div>
  )
}

/**
 * 区里显示什么。这些面板自己的实现排在后面（审批卡、任务树、xterm…），
 * 现在按各自的数据源显示「有」还是「没有」，不给白板也不放假数据。
 */
function TabBody({ tab }: { tab: DockTab | null }) {
  const pendingApproval = useAgentStore((s) => s.ctx.pendingApproval)
  const pendingQuestions = useAgentStore((s) => s.ctx.pendingQuestions)
  const agents = useAgentStore((s) => s.agents)
  const activity = useAgentStore((s) => s.ctx.activity)
  const streaming = useAgentStore((s) => s.ctx.streaming)

  const hint = (text: string): React.JSX.Element => (
    <p className="px-1 py-2 text-[11px] text-muted-foreground">{text}</p>
  )

  switch (tab) {
    case 'approval':
      return pendingApproval
        ? (
            <div className="text-[11px]">
              <p className="font-medium text-foreground">{pendingApproval.toolName}</p>
              <p className="mt-1 text-muted-foreground">{pendingApproval.message}</p>
            </div>
          )
        : hint('没有等你审批的请求')
    case 'question':
      return pendingQuestions.length > 0
        ? (
            <ul className="space-y-1 text-[11px] text-foreground">
              {pendingQuestions.map((question) => (
                <li key={question.id}>{question.header}</li>
              ))}
            </ul>
          )
        : hint('没有等你回答的问题')
    case 'roster':
      return agents.length > 1
        ? (
            <ul className="space-y-1 text-[11px]">
              {agents.map((agent) => (
                <li key={agent.id} className="truncate">
                  {agent.id === 'main' ? '主 Agent' : agent.name || agent.summary || agent.id.slice(0, 8)}
                </li>
              ))}
            </ul>
          )
        : hint('还没有派出去的 agent')
    case 'tasks':
      return streaming ? hint(activity ?? '正在跑') : hint('没有正在跑的任务')
    case 'terminal':
      return hint('任务输出会接在底栏，这里留给独立终端')
    case 'outline':
      return <OutlinePanel />
    case 'backlinks':
      return <BacklinksPanel />
    case 'properties':
      return <PropertiesPanel />
    case 'diff':
      return hint('agent 改过的文件会在这里按文件列出来')
    case 'plugin':
      return hint('插件面板落在这里（插件系统排在后面做）')
    default:
      return hint('选一个标签')
  }
}
