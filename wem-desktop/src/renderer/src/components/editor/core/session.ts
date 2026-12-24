/**
 * 编辑器和面板之间传当前文档的状态。
 *
 * 编辑器把打开的文档写进来，停靠面板从这里读。面板要跳到某个块也经由这里：先用自己的
 * 办法打开那一篇，再写下要停的块，编辑器拿到树之后滚过去、聚焦。
 */
import { create } from 'zustand'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'

interface EditorSession {
  /** 打开的文档。没有打开的是 null。 */
  docId: string | null
  /** 它所在的工作空间。单文件没有句柄，是 null。没有打开的是 null。 */
  workspace: string | null
  /** 打开的是不在知识库里的单文件：磁盘上的路径。知识库里的文档是 null。 */
  filePath: string | null
  title: string
  /** 文档根下的块。 */
  tree: BlockNodeView[]
  /** 光标所在的块。 */
  focusBlockId: string | null
  /** 要跳过去停下的块。 */
  target: { workspace: string | null; docId: string; blockId: string | null } | null
  /** 图片块在屏幕上拖出来的宽度，占一行的百分比。呈现态，不进文件，重开文档就没有了。 */
  imageWidths: Record<string, number>
}

export const useEditorSession = create<EditorSession>(() => ({
  docId: null,
  workspace: null,
  filePath: null,
  title: '',
  tree: [],
  focusBlockId: null,
  target: null,
  imageWidths: {},
}))

/** 记下一张图拖到的宽度。 */
export function setImageWidth(blockId: string, percent: number): void {
  useEditorSession.setState((state) => ({
    imageWidths: { ...state.imageWidths, [blockId]: percent },
  }))
}

/** 请求停到某一篇文档的某个块上。blockId 不给就停在开头。 */
export function goTo(workspace: string | null, docId: string, blockId: string | null = null): void {
  useEditorSession.setState({ target: { workspace, docId, blockId } })
}

/** 编辑器到位之后调用，请求作废。 */
export function clearTarget(): void {
  useEditorSession.setState({ target: null })
}