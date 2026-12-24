/**
 * TabContent — 标签种类 → 界面
 *
 * 会话、助手、笔记、代码、终端，每一个都只是一个「标签」，能开进任一窗格。
 * 对话列表与文件树是侧边栏视图，大纲是编辑页的停靠面板，都不在这里。
 * 文件标签（kind: 'code'）按 fileKind 再分派：文本进 Monaco，图片与 PDF 进各自的查看器
 * （查看器用 React.lazy 按需拉，不进主包；加载中走骨架屏）。
 * 终端标签（kind: 'terminal'）同样懒加载（xterm.js 与它的样式不进主包）。
 */

import { lazy, Suspense } from 'react'
import type { LayoutTab } from '@/layout/windowModel'
import { fileKind } from '@/api/fileKind'
import { AssistantPanel } from '@/components/agent/AssistantPanel'
import { FolderChatPanel } from '@/components/agent/FolderChatPanel'
import { FileEditor } from '@/components/files/FileEditor'
import EditorPage from '@/components/editor/EditorPage'
import { SkeletonList } from '@/components/ui/skeleton'
import { closeTabWithConfirm } from './closeTab'

const ImageViewer = lazy(() =>
  import('@/components/files/ImageViewer').then((module) => ({ default: module.ImageViewer })),
)
const PdfViewer = lazy(() =>
  import('@/components/files/PdfViewer').then((module) => ({ default: module.PdfViewer })),
)
const TerminalView = lazy(() =>
  import('@/components/terminal/TerminalView').then((module) => ({ default: module.TerminalView })),
)

function Hint({ children }: { children: React.ReactNode }) {
  return <p className="px-3 py-4 text-center text-xs text-muted-foreground">{children}</p>
}

/** 一个文件标签的内容：按扩展名分派，换文件由调用方的 key 重挂 */
function FileTab({ filePath }: { filePath: string }) {
  const loading = <SkeletonList rows={10} className="p-3" />
  switch (fileKind(filePath)) {
    case 'image':
      return (
        <Suspense fallback={loading}>
          <ImageViewer filePath={filePath} />
        </Suspense>
      )
    case 'pdf':
      return (
        <Suspense fallback={loading}>
          <PdfViewer filePath={filePath} />
        </Suspense>
      )
    case 'code':
      return <FileEditor filePath={filePath} />
    case 'note':
      // 笔记标签（kind: 'note'）走上面的 case；.wemd 由 openPathTab 开成笔记标签
      return <Hint>笔记在笔记标签里打开</Hint>
  }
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
      return tab.filePath !== undefined ? <FileTab key={tab.filePath} filePath={tab.filePath} /> : <Hint>这个代码标签缺少文件路径</Hint>
    case 'terminal':
      if (tab.terminalId === undefined) return <Hint>这个终端标签缺少会话信息</Hint>
      return (
        <Suspense fallback={<SkeletonList rows={10} className="p-3" />}>
          <TerminalView terminalId={tab.terminalId} onCloseTab={() => closeTabWithConfirm(tab)} />
        </Suspense>
      )
  }
}
