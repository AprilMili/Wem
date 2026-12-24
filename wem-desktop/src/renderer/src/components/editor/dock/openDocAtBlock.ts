/**
 * 从停靠面板跳到某一篇文档的某个块：先把那一篇变成活动标签，再请编辑器停到块上。
 * 标签的标题是打开那一刻的占位，之后以编辑器读到的为准；标签记文档 id 和它属于哪个知识库
 * （根路径），句柄由编辑页按根自己取。
 */
import { goTo } from '@/components/editor/core/session'
import { useWindowStore } from '@/layout/windowStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'

export function openDocAtBlock(
  workspace: string,
  docId: string,
  title: string,
  blockId: string | null = null,
): void {
  // 它属于传进来这个句柄的知识库：标签记根路径，不记句柄
  const root = useWorkspaceStore.getState().list.find((base) => base.id === workspace)?.root
  // 已经是活动标签时 openTab 只是再置一次活动，不会重复打开
  useWindowStore
    .getState()
    .openTab({
      id: docId,
      kind: 'note',
      title: title || '无标题',
      documentId: docId,
      workspaceRoot: root,
    })
  goTo(workspace, docId, blockId)
}