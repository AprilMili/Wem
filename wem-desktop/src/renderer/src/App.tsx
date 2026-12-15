/**
 * App — 左活动栏 → 左侧边栏 → 窗口区 → 右侧边栏 → 右活动栏
 *
 * 左边活动栏两个上下文入口，中间窗口区可分屏，右边活动栏放着知识库这条参考视图。
 * 左侧边栏随上下文整体换：个人主页（对话）或工作台（文件、这个文件夹的对话）；会话、笔记、代码、
 * 大纲这些都是「标签」，开在焦点窗格，能在窗格之间搬，拖到窗格边缘能拆分。标签按上下文各自记忆，
 * 切上下文时窗口区整体换。标题栏是自绘的（TitleBar：拖拽区 + 汉堡菜单 + 窗口按钮），
 * 命令面板是浮层（不属于任何窗格）。
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import { CommandPalette } from '@/components/CommandPalette'
import { ActivityBar } from '@/components/layout/ActivityBar'
import { Sidebar } from '@/components/layout/Sidebar'
import { TitleBar } from '@/components/layout/TitleBar'
import { WindowArea } from '@/components/layout/WindowArea'
import { RightSidebar } from '@/components/layout/RightSidebar'
import { RightActivityBar } from '@/components/layout/RightActivityBar'
import { SettingsDialog } from '@/components/settings/SettingsDialog'
import { TooltipProvider } from '@/components/ui/tooltip'
import { ThemeProvider } from '@/theme'
import { contextKeyOf } from '@/layout/contextModel'
import { useContextStore } from '@/layout/contextStore'
import { useMenuActions } from '@/layout/appMenu'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useSettingsStore } from '@/stores/settingsStore'
import { useFolderStore } from '@/stores/folderStore'

function AppInner() {
  const [cmdOpen, setCmdOpen] = useState(false)
  const [settingsOpen, setSettingsOpen] = useState(false)
  // 设置对话框只有一个：活动栏的齿轮、汉堡菜单、Ctrl+, 都开它
  const openSettings = useCallback((): void => setSettingsOpen(true), [])
  useMenuActions(openSettings)

  // 布局从主进程的本地配置恢复（重启原样）；读之前先按默认布局画
  const hydrate = useWindowStore((s) => s.hydrate)
  useEffect(() => {
    void hydrate()
  }, [hydrate])

  // 同一个上下文里换了文件夹（改个人空间路径）或它对应的知识库后，指向旧文件夹的 code / note 标签
  // 跟着关掉；会话标签不受影响。切上下文不算：每个上下文的标签是它自己的，没有新旧可言。
  // 要等布局读完：读之前关的是默认布局，读完又被持久化的那份盖回去
  const hydrated = useWindowStore((s) => s.hydrated)
  const closeTabsOutside = useWindowStore((s) => s.closeTabsOutside)
  const folder = useFolderStore((s) => s.dir)
  const workspace = useWorkspaceStore((s) => s.current)
  const contextKey = contextKeyOf(useContextStore((s) => s.current))
  const lastContextKey = useRef<string | null>(null)
  useEffect(() => {
    const switched = lastContextKey.current !== null && lastContextKey.current !== contextKey
    lastContextKey.current = contextKey
    if (hydrated && !switched) closeTabsOutside(folder, workspace)
  }, [hydrated, folder, workspace, closeTabsOutside, contextKey])

  // Cmd/Ctrl+K → 命令面板（浮层，不属于任何区）
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key === 'k') {
        event.preventDefault()
        setCmdOpen((open) => !open)
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [])

  // 启动时按当前工作文件夹找回知识库工作空间的句柄（文档、@ 引用、命令面板都带着它调接口）
  const initWorkspaces = useWorkspaceStore((s) => s.init)
  useEffect(() => {
    void initWorkspaces()
  }, [initWorkspaces])

  const loadRemote = useSettingsStore((s) => s.loadRemote)
  useEffect(() => {
    loadRemote()
  }, [loadRemote])

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-background text-foreground">
      <TitleBar />
      <div className="flex min-h-0 min-w-0 flex-1">
        <ActivityBar settingsOpen={settingsOpen} onOpenSettings={openSettings} />
        <Sidebar />
        <WindowArea />
        <RightSidebar />
        <RightActivityBar />
      </div>
      <CommandPalette open={cmdOpen} onClose={() => setCmdOpen(false)} />
      <SettingsDialog open={settingsOpen} onOpenChange={setSettingsOpen} />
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
