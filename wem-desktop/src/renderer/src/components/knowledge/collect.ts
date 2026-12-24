/**
 * 收录一篇不在知识库里的 .wemd：documents.collect 把文件移进知识库的文件夹、索引进上，
 * 开着的单文件标签换成知识库里的文档标签，再把这个知识库选中（面板列它的文档）。
 *
 * 目标文件夹不在就由 daemon 建出来；收录失败（文件已经不在、重名、连不上）原样抛给调用方。
 */

import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import { collectDocument } from '@/api/knowledge'
import { useWindowStore } from '@/layout/windowStore'
import type { KnowledgeBase } from '@/stores/knowledgeBases'
import { useWorkspaceStore } from '@/stores/workspaceStore'

export async function collectToKnowledge(
  workspace: KnowledgeBase,
  folder: string,
  path: string,
): Promise<DocumentSnapshot> {
  const snapshot = await collectDocument(workspace.id, folder, path)
  const docId = snapshot.document.id
  const { panes, openTab, closeTab } = useWindowStore.getState()
  const looseTab = Object.values(panes.tabs).find(
    (tab) => tab.kind === 'note' && tab.documentId === undefined && tab.filePath === path,
  )
  // 先开知识库里的文档标签（开在当前焦点窗格并激活），再关掉单文件那个：窗格不会空一下
  openTab({
    id: docId,
    kind: 'note',
    title: snapshot.document.title || '无标题',
    documentId: docId,
    workspaceRoot: workspace.root,
  })
  if (looseTab !== undefined) closeTab(looseTab.id)
  useWorkspaceStore.getState().select(workspace.id)
  return snapshot
}
