// ─── Drag-Drop ───

/** 拖拽放置目标位置 */
export type DropPosition = 'before' | 'after'

/** 当前拖拽放置目标 */
export interface DropTarget {
  /** 放置目标块 ID */
  blockId: string
  /** 放置位置：目标块之前 / 之后 / 作为子块 */
  position: DropPosition
}

/** 拖拽状态（WemEditor 维护，下传给 BlockContainer） */
export interface DragState {
  /** 正在拖拽的块 ID */
  draggingBlockId: string | null
  /** 当前放置目标 */
  dropTarget: DropTarget | null
}

/** 拖拽事件处理函数（由 useBlockDrag 返回，传入 BlockContainer） */
export interface DragHandlers {
  onDragStart: (e: React.DragEvent, blockId: string) => void
  onDragOver: (e: React.DragEvent, blockId: string) => void
  onDragLeave: (e: React.DragEvent, blockId: string) => void
  onDrop: (e: React.DragEvent, blockId: string) => void
  onDragEnd: (e: React.DragEvent) => void
}