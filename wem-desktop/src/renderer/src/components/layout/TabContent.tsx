/**
 * TabContent — 标签种类 → 界面
 *
 * 会话、助手、笔记、代码，每一个都只是一个「标签」，能开进任一窗格。
 * 对话列表与文件树是侧边栏视图，大纲是编辑页的停靠面板，都不在这里。
 */

import type { LayoutTab } from '@/layout/windowModel'
import { AssistantPanel } from '@/components/agent/AssistantPanel'
import { FolderChatPanel } from '@/components/agent/FolderChatPanel'
import { FileEditor } from '@/components/file-viewer/FileEditor'
import EditorPage from '@/components/editor/EditorPage'

function Hint({ children }: { children: React.ReactNode }) {
  return <p className="px-3 py-4 text-center text-xs text-muted-foreground">{children}</p>
}

export function TabContent({ tab, active }: { tab: LayoutTab; active: boolean }) {
  switch (tab.kind) {
    case 'chat':
      return <FolderChatPanel tabKey={tab.id} sessionId={tab.sessionId ?? null} />
    case 'assistant':
      return <AssistantPanel />
    case 'note':
      return tab.documentId !== undefined ? (
        <EditorPage documentId={tab.documentId} active={active} />
      ) : (
        <Hint>这个笔记标签缺少文档信息</Hint>
      )
    case 'code':
      return tab.filePath !== undefined ? <FileEditor filePath={tab.filePath} /> : <Hint>这个代码标签缺少文件路径</Hint>
  }
}
