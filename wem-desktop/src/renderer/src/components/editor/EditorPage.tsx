/**
 * EditorPage — 文档编辑页（笔记标签的内容）
 *
 * 标题、正文都归 WemEditor：它打开文档、改标题、改正文，走同一条带版本号的提交队列。
 * 这里只做两件事：左右的停靠面板（读的是同一份 session），以及把编辑器报上来的标题
 * 同步到标签上。标签只记文档 id；工作空间句柄从 workspaceStore 取（句柄只在一回 daemon
 * 进程里有效，不随布局持久化）。
 */
import { useEffect } from 'react'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useEditorDock } from './dock'
import { EditorDock } from './dock/EditorDock'
import { WemEditor } from './WemEditor'
import { useEditorSession } from './core/session'

interface Props {
  documentId: string
  /** 这个标签是不是当前活动标签：只有活动的那篇才把树写进编辑器 session */
  active: boolean
}

export default function EditorPage({ documentId, active }: Props) {
  const workspace = useWorkspaceStore((state) => state.current)
  const title = useEditorSession((state) => (state.docId === documentId ? state.title : ''))
  const retitle = useWindowStore((state) => state.retitle)
  const dock = useEditorDock()

  // 编辑器报上来的标题变了，标签上的名字跟着改
  useEffect(() => {
    if (title) retitle(documentId, title)
  }, [documentId, title, retitle])

  return (
    <EditorDock items={dock.items} layout={dock.layout} onLayoutChange={dock.setLayout}>
      <main className="flex-1 min-h-0 overflow-y-auto min-w-0">
        {workspace === null ? (
          // 知识库还没打开（启动那一下，或打开失败）：编辑器没有句柄可用，先给一句话
          <p className="px-3 py-4 text-center text-xs text-muted-foreground">知识库还没打开，文档稍后才能显示</p>
        ) : (
          <div className="max-w-3xl mx-auto px-8 py-12">
            <WemEditor
              workspace={workspace}
              documentId={documentId}
              active={active}
              placeholder="输入内容，或输入 / 插入块…"
            />
          </div>
        )}
      </main>
    </EditorDock>
  )
}
