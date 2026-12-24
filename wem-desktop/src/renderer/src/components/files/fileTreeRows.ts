/**
 * 文件树的扁平显示序列：展开表 + 每个目录的 listing 合成一行行可画的节点，
 * 目录的加载中 / 空目录 / 错误 / 还有更多也按同高说明行插在它下面。
 * 键盘与 roving tabindex 只认 entry 节点；说明行不进焦点序列。
 */

import type { DirectoryEntryView, DirectoryListingView } from '@/api/fs'
import { compareTreeEntries } from '@/components/tree/treeOrder'
import { visibleFileEntries } from './fileTreeFilter'

export interface FileDirState {
  listing: DirectoryListingView | null
  at: number | null
  error: string | null
  loading: boolean
}

export type FileDirStates = Record<string, FileDirState>

export interface FileEntryNode {
  type: 'entry'
  key: string
  entry: DirectoryEntryView
  depth: number
  expanded: boolean
}

export interface FileHintNode {
  type: 'hint'
  key: string
  depth: number
  tone: 'muted' | 'danger'
  text: string
  loading?: boolean
  folderPath?: string
}

export type FileDisplayNode = FileEntryNode | FileHintNode

export function directoryKey(folder: string, path: string): string {
  return path === folder || path.toLowerCase() === folder.toLowerCase() ? folder : path
}

function sortedEntries(entries: readonly DirectoryEntryView[]): DirectoryEntryView[] {
  return [...entries].sort((a, b) =>
    compareTreeEntries({ name: a.name, isFolder: a.is_directory }, { name: b.name, isFolder: b.is_directory }),
  )
}

export function buildFileDisplayNodes({
  folder,
  states,
  expanded,
  hiddenRoots,
}: {
  folder: string
  states: FileDirStates
  expanded: ReadonlySet<string>
  hiddenRoots: readonly string[]
}): FileDisplayNode[] {
  const out: FileDisplayNode[] = []
  const walk = (entries: readonly DirectoryEntryView[], depth: number): void => {
    for (const entry of sortedEntries(visibleFileEntries(entries, hiddenRoots))) {
      const isExpanded = entry.is_directory && expanded.has(entry.path)
      out.push({
        type: 'entry',
        key: `entry:${entry.path}`,
        entry,
        depth,
        expanded: isExpanded,
      })
      if (!isExpanded) continue
      const state = states[directoryKey(folder, entry.path)]
      if (state?.error != null) {
        out.push({
          type: 'hint',
          key: `error:${entry.path}`,
          depth: depth + 1,
          tone: 'danger',
          text: state.listing === null ? `读不出来：${state.error}` : `更新失败：${state.error}`,
          folderPath: entry.path,
        })
      }
      if (state?.listing == null) {
        if (state?.error == null) {
          out.push({ type: 'hint', key: `loading:${entry.path}`, depth: depth + 1, tone: 'muted', text: '', loading: true })
        }
        continue
      }
      const children = visibleFileEntries(state.listing.entries, hiddenRoots)
      if (children.length === 0) {
        out.push({ type: 'hint', key: `empty:${entry.path}`, depth: depth + 1, tone: 'muted', text: '空目录' })
      } else {
        walk(children, depth + 1)
      }
      if (state.listing.has_more) {
        out.push({
          type: 'hint',
          key: `more:${entry.path}`,
          depth: depth + 1,
          tone: 'muted',
          text: '还有更多（每页 500 条）',
        })
      }
    }
  }
  const rootState = states[folder]
  if (rootState?.listing != null) walk(rootState.listing.entries, 0)
  return out
}

export function insertBeforeKey(
  nodes: readonly FileDisplayNode[],
  key: string,
  inserted: FileDisplayNode,
): FileDisplayNode[] {
  const index = nodes.findIndex((node) => node.key === key)
  if (index < 0) return [...nodes, inserted]
  return [...nodes.slice(0, index), inserted, ...nodes.slice(index)]
}

export function insertAfterKey(
  nodes: readonly FileDisplayNode[],
  key: string,
  inserted: FileDisplayNode,
): FileDisplayNode[] {
  const index = nodes.findIndex((node) => node.key === key)
  if (index < 0) return [...nodes, inserted]
  return [...nodes.slice(0, index + 1), inserted, ...nodes.slice(index + 1)]
}