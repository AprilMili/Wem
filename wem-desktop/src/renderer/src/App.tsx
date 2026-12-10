import { useCallback, useEffect, useState } from 'react'
import { Panel, PanelGroup, PanelResizeHandle } from 'react-resizable-panels'
import { SidebarSlot } from '@/components/layout/SidebarSlot'
import { ActivityBar } from '@/components/layout/ActivityBar'
import { FolderBar } from '@/components/layout/FolderBar'
import { TopBar } from '@/components/layout/TopBar'
import { BottomBar } from '@/components/layout/BottomBar'
import { RightDock, RightDockRail } from '@/components/layout/RightDock'
import { CommandPalette } from '@/components/CommandPalette'
import { useTabStore } from '@/stores/tabStore'
import { useLayoutStore } from '@/stores/layoutStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useSettingsStore } from '@/stores/settingsStore'
import { TooltipProvider } from '@/components/ui/tooltip'
import { ThemeProvider } from '@/theme'
import { EditorArea } from '@/components/editor-area'
import { MAX_DOCK_WIDTH, MIN_DOCK_WIDTH } from '@/layout/dockModel'
import { useDockStore } from '@/layout/dockStore'

function AppInner() {
  const groups = useTabStore((s) => s.groups)
  const activeGroupId = useTabStore((s) => s.activeGroupId)
  const switchTab = useTabStore((s) => s.switchTab)
  const panels = useLayoutStore((s) => s.panels)
  const hasLeft = panels.some((p) => p.slot === 'left')
  const [cmdOpen, setCmdOpen] = useState(false)
  const dock = useDockStore((s) => s.layout)
  const hydrateDock = useDockStore((s) => s.hydrate)
  const setDockWidth = useDockStore((s) => s.setWidth)

  // 布局从主进程的本地配置恢复（重启原样）；读之前先按默认布局画
  useEffect(() => {
    void hydrateDock()
  }, [hydrateDock])

  // 激活的 document tab id（左侧文档树高亮用）
  const activeGroup = groups.find((g) => g.id === activeGroupId)
  const activeTab = activeGroup?.tabs.find((t) => t.id === activeGroup?.activeTabId)
  const activeDocId = activeTab?.type === 'document' ? activeTab.id : null

  // Cmd/Ctrl+K → 命令面板
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key === 'k') {
        e.preventDefault()
        setCmdOpen((v) => !v)
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [])

  useEffect(() => {
    const handler = (e: Event) => {
      const { id } = (e as CustomEvent).detail
      switchTab(id)
    }
    window.addEventListener('wem:navigate-doc', handler)
    return () => window.removeEventListener('wem:navigate-doc', handler)
  }, [switchTab])

  // 工作空间列表是全局的：文档侧栏、命令面板、对话里的 @ 引用都要知道当前在哪一个工作空间里，
  // 所以在这里起一次，不等哪个面板挂载
  const initWorkspaces = useWorkspaceStore((s) => s.init)
  useEffect(() => {
    void initWorkspaces()
  }, [initWorkspaces])

  const loadRemote = useSettingsStore((s) => s.loadRemote)
  useEffect(() => {
    loadRemote()
  }, [loadRemote])

  const setActiveDocId = useCallback(
    (id: string | null) => {
      if (id) switchTab(id)
    },
    [switchTab],
  )

  const sidebarContentProps = { activeDocId, setActiveDocId }

  return (
    <div className="flex flex-col h-screen overflow-hidden bg-background text-foreground">
      <FolderBar />
      <TopBar onOpenSearch={() => setCmdOpen(true)} />
      <div className="flex flex-1 min-h-0">
        {hasLeft && <ActivityBar side="left" />}
        {hasLeft && <SidebarSlot side="left" {...sidebarContentProps} />}
        {/* 工作区与右栏之间可拖宽度；右栏收起时只剩一条窄轨 */}
        <PanelGroup
          direction="horizontal"
          id="wem-main-columns"
          className="flex-1 min-w-0"
          onLayout={(sizes) => {
            const right = sizes[1]
            if (typeof right === 'number') setDockWidth(right)
          }}
        >
          <Panel order={0} minSize={40} className="min-w-0">
            <div className="flex h-full min-h-0 min-w-0">
              <EditorArea />
            </div>
          </Panel>
          {!dock.collapsed && (
            <>
              <PanelResizeHandle className="w-1 shrink-0 bg-border/60 hover:bg-primary/40 data-[resize-handle-state=drag]:bg-primary/60" />
              <Panel
                order={1}
                defaultSize={dock.width}
                minSize={MIN_DOCK_WIDTH}
                maxSize={MAX_DOCK_WIDTH}
                className="min-w-0"
              >
                <RightDock />
              </Panel>
            </>
          )}
        </PanelGroup>
        {dock.collapsed && <RightDockRail />}
      </div>
      <BottomBar />
      <CommandPalette open={cmdOpen} onClose={() => setCmdOpen(false)} />
    </div>
  )
}

function App() {
  return (
    <ThemeProvider>
      <TooltipProvider>
        <AppInner />
      </TooltipProvider>
    </ThemeProvider>
  )
}

export default App
