/**
 * App — 左活动栏 → 左侧边栏 → 窗口区 → 右侧边栏 → 右活动栏
 *
 * 左边活动栏是个人空间 / 工作台两个功能区（加底部的设置），中间窗口区可分屏，右边活动栏放着知识库。
 * 左侧边栏显示哪个功能区的视图由活动栏决定：个人空间是对话，工作台是文件 + 这个文件夹的对话；
 * 会话、笔记、代码这些都是「标签」，开在焦点窗格，能在窗格之间搬，拖到窗格边缘能拆分。
 * 没有上下文这回事：标签只有一套，侧边栏里点什么都不整体换窗口区。标题栏是自绘的
 * （TitleBar：拖拽区 + 汉堡菜单 + 窗口按钮），命令面板是浮层（不属于任何窗格）。
 */

import { useCallback, useEffect, useState } from 'react'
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
import { useMenuActions } from '@/layout/appMenu'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useSettingsStore } from '@/stores/settingsStore'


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

  // 启动时按个人空间路径找回知识库工作空间的句柄（文档、@ 引用、命令面板都带着它调接口）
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
