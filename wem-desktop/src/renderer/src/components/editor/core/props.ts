import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { BlockAction as BlockLayerAction } from '@/components/block/BlockActionLayer'
import type { BlockAction } from './actions'
import type { DragHandlers, DragState } from './drag'

// ─── Component Props ───

/** 文本块组件共享 Props */
export interface TextBlockProps {
  block: BlockNodeView
  readonly: boolean
  placeholder?: string
  /** 被选中的块 ID 集合（跨块选中时使用） */
  selectedBlockIds: ReadonlySet<string>
  onContentChange: (blockId: string, content: string) => void
  onAction: (action: BlockAction) => void
}

/** BlockContainer / BlockTreeRenderer 共享 Props */
export interface BlockRendererProps {
  readonly: boolean
  placeholder?: string
  collapsedIds: Set<string>
  /** 被选中的块 ID 集合（从 selection 派生，便于 BlockContainer 快速判断） */
  selectedBlockIds: ReadonlySet<string>
  /** 拖拽状态 */
  dragState: DragState
  /** 拖拽事件处理函数 */
  dragHandlers: DragHandlers
  onContentChange: (blockId: string, content: string) => void
  onAction: (action: BlockAction) => void
  onToggleCollapse: (blockId: string) => void
  /** 块的悬浮动作与右键菜单里的项（BlockActionLayer 画） */
  actions: BlockLayerAction[]
  /** 在文字上按下鼠标，清掉块级选中（Esc 建出来的那套）。不给就没有块级选中可清 */
  onCancelBlock?: () => void
}