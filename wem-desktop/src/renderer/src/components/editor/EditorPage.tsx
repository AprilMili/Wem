/**
 * EditorPage — 文档编辑页（笔记标签的内容）
 *
 * 标题、正文都归 WemEditor：它打开文档、改标题、改正文，走同一条带版本号的提交队列。
 * 这里做三件事：左右的停靠面板（读的是同一份 session）、把编辑器报上来的标题同步到标签上，
 * 以及文档页顶部那条路径面包屑（知识库 › 文件夹 › 标题，像普通文档那样常驻在最上面）。
 * 标签记文档 id 和它属于哪个知识库（根路径）；句柄只在一回 daemon 进程里
 * 有效，不随布局持久化，按根从 workspaceStore 找；切换工作台把关掉旧工作台的知识库后，
 * 活动标签按根 workspaces.open 懒重开（只读、幂等），重开失败才显示「知识库打不开」。
 * 旧的持久化标签没记根，用右侧那个全局知识库。
 * 不在知识库里的单文件只有磁盘路径，不要句柄。
 */
import { useEffect, useState } from 'react'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { EditorDock, useEditorDock } from './dock'
import { WemEditor } from './WemEditor'
import { useEditorSession } from './core/session'
import { DocumentBreadcrumb } from './DocumentBreadcrumb'
import { CONTENT_COLUMN_INSET, CONTENT_COLUMN_SCROLL_INSET } from '@/lib/contentColumn'

type Props =
  | {
      /** 知识库里的文档 id */
      documentId: string
      /** 标签属于哪个知识库：根目录的规范路径；没记就用当前选中的那个 */
      workspaceRoot?: string
      filePath?: undefined
      /** 这个标签是不是当前活动标签：只有活动的那篇才把树写进编辑器 session */
      active: boolean
    }
  | {
      /** 不在知识库里的单文件：磁盘上的路径 */
      filePath: string
      documentId?: undefined
      workspaceRoot?: undefined
      active: boolean
    }

export default function EditorPage(props: Props) {
  const { active } = props
  const tabId = props.filePath ?? props.documentId ?? ''
  const workspaceRoot = props.workspaceRoot
  // 知识库里的文档：按标签记的根找句柄（取不到就是那个知识库没开着）；单文件不用句柄
  const workspace = useWorkspaceStore((state) => {
    if (props.filePath !== undefined) return null
    return workspaceRoot === undefined
      ? state.current
      : (state.list.find((base) => base.root === workspaceRoot)?.id ?? null)
  })
  const title = useEditorSession((state) =>
    props.filePath !== undefined
      ? state.filePath === props.filePath
        ? state.title
        : ''
      : state.docId === props.documentId
        ? state.title
        : '',
  )
  const retitle = useWindowStore((state) => state.retitle)
  const dock = useEditorDock()
  /** 按根找不到句柄时，只在焦点标签上懒重开；失败的那条根与原因 */
  const missingRoot =
    props.filePath === undefined && workspace === null && workspaceRoot !== undefined ? workspaceRoot : null
  const [reopenFailure, setReopenFailure] = useState<{ root: string; message: string } | null>(null)

  // 编辑器报上来的标题变了，标签上的名字跟着改
  useEffect(() => {
    if (title) retitle(tabId, title)
  }, [tabId, title, retitle])

  // 切换工作台会关掉旧工作台的知识库：活动标签按根懒重开（不活动的不抢先开）
  useEffect(() => {
    if (!active || missingRoot === null) return
    let cancelled = false
    void useWorkspaceStore
      .getState()
      .ensureOpenByRoot(missingRoot)
      .catch((cause: unknown) => {
        if (cancelled) return
        setReopenFailure({
          root: missingRoot,
          message: cause instanceof Error ? cause.message : String(cause),
        })
      })
    return () => {
      cancelled = true
    }
  }, [active, missingRoot])

  const reopenError =
    missingRoot !== null && reopenFailure?.root === missingRoot ? reopenFailure.message : null

  return (
    <EditorDock items={dock.items} layout={dock.layout} onLayoutChange={dock.setLayout}>
      <div className="@container flex min-h-0 min-w-0 flex-1 flex-col">
        {/* 面包屑在滚动区外的顶栏，滚动时不跟着走，像普通文档的路径栏 */}
        {props.filePath === undefined && workspace !== null && (
          <div className={`flex h-12 shrink-0 items-center ${CONTENT_COLUMN_INSET}`}>
            <DocumentBreadcrumb workspace={workspace} documentId={props.documentId} title={title} />
          </div>
        )}
        {/* 滚动区留 8px 稳定槽；水平内边距按窗格分档（与对话列同一套，见 lib/contentColumn） */}
        <main className="min-h-0 min-w-0 flex-1 overflow-y-auto [scrollbar-gutter:stable]">
          {props.filePath !== undefined ? (
            <div className={`py-12 ${CONTENT_COLUMN_SCROLL_INSET}`}>
              <WemEditor key={`file:${props.filePath}`} filePath={props.filePath} active={active} placeholder="输入内容，或输入 / 插入块…" />
            </div>
          ) : workspace === null ? (
            // 知识库没开着：活动标签按根懒重开；重开失败才报错，未激活或正在开先给一句话
            active && missingRoot !== null ? (
              reopenError !== null ? (
                <div className={CONTENT_COLUMN_SCROLL_INSET}>
                  <p role="alert" className="py-4 text-center text-xs text-danger">
                    知识库打不开：{reopenError}
                  </p>
                </div>
              ) : (
                <div className={CONTENT_COLUMN_SCROLL_INSET}>
                  <p className="py-4 text-center text-xs text-muted-foreground">正在打开知识库…</p>
                </div>
              )
            ) : (
              <div className={CONTENT_COLUMN_SCROLL_INSET}>
                <p className="py-4 text-center text-xs text-muted-foreground">知识库还没打开，文档稍后才能显示</p>
              </div>
            )
          ) : (
            <div className={`pt-8 pb-12 ${CONTENT_COLUMN_SCROLL_INSET}`}>
              <WemEditor
                key={`doc:${workspace}:${props.documentId}`}
                workspace={workspace}
                documentId={props.documentId}
                active={active}
                placeholder="输入内容，或输入 / 插入块…"
              />
            </div>
          )}
        </main>
      </div>
    </EditorDock>
  )
}
