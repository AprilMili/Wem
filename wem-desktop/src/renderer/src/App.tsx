/**
 * App — 整个应用就是一棵分割树
 *
 * 没有固定外壳：会话流、笔记、代码、终端、审批、任务、大纲、属性、diff、文件树、
 * 会话树、设置全都是「标签」，能开进任意区（上限四个）。窗口框架只剩系统标题栏，
 * 命令面板是浮层（不属于任何区）。
 */

import { useEffect, useState } from 'react'
import { CommandPalette } from '@/components/CommandPalette'
import { RegionTree } from '@/components/layout/RegionTree'
import { TooltipProvider } from '@/components/ui/tooltip'
import { ThemeProvider } from '@/theme'
import { useRegionStore } from '@/layout/regionStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useSettingsStore } from '@/stores/settingsStore'

function AppInner() {
  const [cmdOpen, setCmdOpen] = useState(false)

  // 布局从主进程的本地配置恢复（重启原样）；读之前先按默认布局画
  const hydrate = useRegionStore((s) => s.hydrate)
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

  // 工作空间列表是全局的：文件树、文档树、命令面板都要知道当前在哪一个工作空间里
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
      <RegionTree />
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
