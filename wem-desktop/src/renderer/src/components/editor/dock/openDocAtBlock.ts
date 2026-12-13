/**
 * 从停靠面板跳到某一篇文档的某个块：先把那一篇变成活动标签页，再请编辑器停到块上。
 * 标签页的标题是打开那一刻的占位，之后以编辑器读到的为准。
 */
import { goTo } from '@/components/editor/core/session'
import { useRegionStore } from '@/layout/regionStore'

export function openDocAtBlock(
  workspace: string,
  docId: string,
  title: string,
  blockId: string | null = null,
): void {
  // 已经是活动标签页时 openTab 只是再置一次活动，不会重复打开
  useRegionStore
    .getState()
    .openTab({
      id: docId,
      kind: 'note',
      title: title || '无标题',
      documentId: docId,
      workspace,
    })
  goTo(workspace, docId, blockId)
}