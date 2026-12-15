/**
 * TabContent — 标签种类 → 界面
 *
 * 会话、助手、笔记、代码、大纲，每一个都只是一个「标签」，能开进任一窗格。
 * 对话列表与文件树是侧边栏视图，不在这里。
 */

import type { LayoutTab } from '@/layout/windowModel'
import { AssistantPanel } from '@/components/agent/AssistantPanel'
import { FolderChatPanel } from '@/components/agent/FolderChatPanel'
import { OutlinePanel } from '@/components/editor/dock/OutlinePanel'
import { FileEditor } from '@/components/file-viewer/FileEditor'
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
      return tab.filePath !== undefined ? <FileEditor filePath={tab.filePath} /> : <Hint>这个代码标签缺少文件路径</Hint>
    case 'outline':
      return <OutlinePanel />
  }
}
