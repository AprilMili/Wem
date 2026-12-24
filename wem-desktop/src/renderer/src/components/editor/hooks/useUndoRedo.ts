/**
 * 撤销和重做。栈只记「改之前是什么」，这里把树换回去，再让后端追上。
 *
 * 栈只在内存里：后端还没有撤销历史，换一篇文档或者重新打开就没有了。
 */
import { useCallback } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { applyUndoResult } from '../core/undo/apply'
import type { UndoStack } from '../core/undo/UndoStack'

interface UseUndoRedoOptions {
  undoStackRef: React.RefObject<UndoStack>
  getTree: () => BlockNodeView[]
  setTreeSync: (updater: (prev: BlockNodeView[]) => BlockNodeView[]) => void
  cancelPendingSave: (blockId: string) => void
  /** 结构换树前把待发正文补发，不丢打字 */
  flushPendingSaves: () => void
  /** 保存一个块的正文。 */
  saveContent: (blockId: string, content: string) => void
  /** 把整棵树换成目标的样子，并让后端追上。 */
  restoreTree: (target: BlockNodeView[]) => void
}

export function useUndoRedo({
  undoStackRef,
  getTree,
  setTreeSync,
  cancelPendingSave,
  flushPendingSaves,
  saveContent,
  restoreTree,
}: UseUndoRedoOptions) {
  const apply = useCallback(
    (result: Parameters<typeof applyUndoResult>[0]) =>
      applyUndoResult(result, {
        getTree,
        setTreeSync,
        cancelPendingSave,
        flushPendingSaves,
        saveContent,
        restoreTree,
      }),
    [getTree, setTreeSync, cancelPendingSave, flushPendingSaves, saveContent, restoreTree],
  )

  const handleUndo = useCallback(() => {
    const result = undoStackRef.current.popUndo()
    if (result) apply(result)
  }, [apply, undoStackRef])

  const handleRedo = useCallback(() => {
    const result = undoStackRef.current.popRedo()
    if (result) apply(result)
  }, [apply, undoStackRef])

  return { handleUndo, handleRedo }
}
