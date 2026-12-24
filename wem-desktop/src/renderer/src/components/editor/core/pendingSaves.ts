/**
 * 还没发出去的正文去哪：离开文档、跑结构命令、撤销结构变更之前，先把它们排进提交队列。
 * 打字 300 毫秒后才发；中间夹进一个结构命令或换一篇文档，直接丢掉定时器就等于没存，
 * 撤销快照里树已经是新正文、后端却还是旧的，之后重开就把这段吃掉了。
 */
import type { DocTreeView } from '@/api/generated/DocTreeView'

export interface PendingSaves {
  /** 正文改了、还没发出去的块 id */
  pendingBlockIds: () => string[]
  /** 取走一块待发的正文（定时器取消）；没有就 null */
  takePending: (blockId: string) => string | null
}

/** 把每块待发正文取出来交给 save（save 排进提交队列）。 */
export function flushPendingSaves(
  pending: PendingSaves,
  save: (blockId: string, content: string) => void,
): void {
  for (const blockId of pending.pendingBlockIds()) {
    const content = pending.takePending(blockId)
    if (content !== null) save(blockId, content)
  }
}

export interface LeaveSources extends PendingSaves {
  isFile: boolean
  /** 同步取此刻的整棵树；入队之后 treeRef 可能已经是下一篇的 */
  buildFileTree: () => DocTreeView
}

export interface LeaveCommit {
  /** 单文件：整棵树存回文件，版本号由队列前一步交回 */
  commitFile: (label: string, tree: DocTreeView) => void
  /** 知识库文档：按块写回正文 */
  commitContent: (blockId: string, content: string) => void
}

/** 离开文档前把待发正文排进提交队列。 */
export function flushBeforeLeave(sources: LeaveSources, commit: LeaveCommit): void {
  const pending = sources.pendingBlockIds()
  if (pending.length === 0) return
  if (sources.isFile) {
    commit.commitFile('leave', sources.buildFileTree())
    return
  }
  for (const blockId of pending) {
    const content = sources.takePending(blockId)
    if (content !== null) commit.commitContent(blockId, content)
  }
}