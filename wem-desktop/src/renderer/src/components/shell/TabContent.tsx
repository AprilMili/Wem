/**
 * TabContent — 标签种类 → 界面
 *
 * 会话、助手、笔记、代码，每一个都只是一个「标签」，能开进任一窗格。
 * 对话列表与文件树是侧边栏视图，大纲是编辑页的停靠面板，都不在这里。
 */

import type { LayoutTab } from '@/layout/windowModel'
import { AssistantPanel } from '@/components/agent/AssistantPanel'
import { FolderChatPanel } from '@/components/agent/FolderChatPanel'
import { FileEditor } from '@/components/files/FileEditor'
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
      // 知识库里的文档有 documentId；不在知识库里的单文件笔记只有磁盘路径
      if (tab.documentId !== undefined) {
        return <EditorPage documentId={tab.documentId} workspaceRoot={tab.workspaceRoot} active={active} />
      }
      if (tab.filePath !== undefined) return <EditorPage filePath={tab.filePath} active={active} />
      return <Hint>这个笔记标签缺少文档信息</Hint>
    case 'code':
      // 一个文件一份组件状态（loaded/failure/comparing）：换文件要重挂，不能把上一个文件的状态带过去
      return tab.filePath !== undefined ? <FileEditor key={tab.filePath} filePath={tab.filePath} /> : <Hint>这个代码标签缺少文件路径</Hint>
  }
}
