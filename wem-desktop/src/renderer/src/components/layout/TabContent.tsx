/**
 * TabContent — 标签种类 → 界面
 *
 * 会话流、笔记、代码、终端、审批、任务、大纲、属性、diff、文件树、会话树、设置，
 * 每一个都只是一个「标签」，能开进任意区。没有主区/停靠区之分。
 */

import type { LayoutTab } from '@/layout/regionModel'
import { AssistantPanel } from '@/components/agent/AssistantPanel'
import { FolderChatPanel } from '@/components/agent/FolderChatPanel'
import { ApprovalPanel } from '@/components/agent/ApprovalPanel'
import { TasksPanel } from '@/components/agent/TasksPanel'
import { SessionsPanel } from '@/components/agent/SessionsPanel'
import { DiffPanel } from '@/components/agent/DiffPanel'
import { OutlinePanel } from '@/components/editor/dock/OutlinePanel'
import { PropertiesPanel } from '@/components/editor/dock/PropertiesPanel'
import { CodePreview } from '@/components/file-viewer/CodePreview'
import { FileTree } from './FileTree'
import { Sidebar } from './Sidebar'
import { TaskTerminal } from './TaskTerminal'
import { SettingsBody } from '@/components/settings/SettingsDialog'
import EditorPage from '@/pages/EditorPage'

function Hint({ children }: { children: React.ReactNode }) {
  return <p className="px-3 py-4 text-center text-xs text-muted-foreground">{children}</p>
}

export function TabContent({ tab, active }: { tab: LayoutTab; active: boolean }) {
  switch (tab.kind) {
    case 'chat':
      return <FolderChatPanel />
    case 'assistant':
      return <AssistantPanel />
    case 'note':
      return tab.documentId !== undefined && tab.workspace !== undefined ? (
        <EditorPage documentId={tab.documentId} workspace={tab.workspace} active={active} />
      ) : (
        <Hint>这个笔记标签缺少文档信息</Hint>
      )
    case 'code':
      return tab.filePath !== undefined ? <CodePreview filePath={tab.filePath} /> : <Hint>这个代码标签缺少文件路径</Hint>
    case 'terminal':
      return <TaskTerminal />
    case 'tasks':
      return <TasksPanel />
    case 'approval':
      return <ApprovalPanel />
    case 'outline':
      return <OutlinePanel />
    case 'properties':
      return <PropertiesPanel />
    case 'diff':
      return <DiffPanel />
    case 'files':
      return <FileTree />
    case 'sessions':
      return <SessionsPanel />
    case 'documents':
      return <Sidebar activeId={null} onActiveChange={() => {}} />
    case 'settings':
      return <SettingsBody />
  }
}