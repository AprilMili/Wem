import { memo } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { BlockActionLayer } from '@/components/block/BlockActionLayer'
import { BlockView, type BlockFeatures } from '@/components/block/BlockView'
import type { BlockRendererProps } from './core/props'
import { ParagraphBlock } from './blocks/ParagraphBlock'
import { HeadingBlock } from './blocks/HeadingBlock'
import { ThematicBreakBlock } from './blocks/ThematicBreakBlock'
import { ListItemBlock } from './blocks/ListItemBlock'
import { BlockquoteBlock } from './blocks/BlockquoteBlock'
import { MathBlock } from './blocks/MathBlock'
import { ImageBlock } from './blocks/ImageBlock'
import { RenderBlock } from './blocks/RenderBlock'
import { VideoBlock } from './blocks/VideoBlock'
import { EmbedBlock } from './blocks/EmbedBlock'
import { AudioBlock } from './blocks/AudioBlock'
import { CalloutBlock } from './blocks/CalloutBlock'
import { headingLevel, listOrdered } from './core/node'
import { UnknownBlock } from './blocks/UnknownBlock'
import { ChevronRight, GripVertical, List, ListOrdered, Plus } from 'lucide-react'
import { focusBlock } from './core/SelectionManager'
import { EditorErrorBoundary } from './contexts/EditorErrorBoundary'
import { matchEvent } from './core/shortcuts/registry'
import { HeavyBlockSlot } from './HeavyBlockSlot'

// ─── BlockNodeView Type → Component 路由 ───

/** 代码块和表格走 BlockView：按能力选实现，这里要的是可编辑；两者是重块，经 HeavyBlockSlot 按需挂载 */
const EDITING: BlockFeatures = { editing: true, streaming: false }

interface ContentRouterProps extends BlockRendererProps {
  block: BlockNodeView
}

function BlockContentRouter({ block, ...props }: ContentRouterProps) {
  switch (block.type) {
    case 'paragraph':
      return <ParagraphBlock block={block} {...props} />
    case 'heading':
      return <HeadingBlock block={block} {...props} />
    case 'thematic_break':
      return <ThematicBreakBlock />
    case 'code_block':
      return (
        <HeavyBlockSlot block={block}>
          <BlockView block={block} features={EDITING} />
        </HeavyBlockSlot>
      )
    case 'list':
      // List 是纯结构容器，不需要渲染内容（子项通过 .wem-block-children 渲染）
      return null
    case 'list_item':
      return <ListItemBlock block={block} {...props} />
    case 'blockquote':
      return <BlockquoteBlock block={block} {...props} />
    case 'math_block':
      return <MathBlock block={block} readonly={props.readonly} onContentChange={props.onContentChange} />
    case 'table':
      return (
        <HeavyBlockSlot block={block}>
          <BlockView block={block} features={EDITING} />
        </HeavyBlockSlot>
      )
    case 'image':
      return <ImageBlock block={block} readonly={props.readonly} onAction={props.onAction} />
    case 'render':
      return <RenderBlock block={block} {...props} />
    case 'video':
      return <VideoBlock block={block} />
    case 'iframe':
    case 'embed':
      return <EmbedBlock block={block} />
    case 'audio':
      return <AudioBlock block={block} />
    case 'callout':
      return <CalloutBlock block={block} {...props} />
    default:
      return <UnknownBlock block={block} />
  }
}

// ─── Drop Indicator ───

/** 拖拽放置指示器 — 在块之间显示蓝色线条 */
function DropIndicator({ position }: { position: 'before' | 'after' }) {
  return <div className={`wem-drop-indicator wem-drop-indicator-${position}`} />
}

// ─── BlockContainer ───

interface BlockContainerProps extends BlockRendererProps {
  block: BlockNodeView
  /** 嵌套深度：list_item 在 list 中的层级，0-based */
  listItemDepth?: number
}

/** 判断一个块是否可折叠（heading 且有子块） */
function isCollapsible(block: BlockNodeView): boolean {
  return (
    (block.type === 'heading' || block.type === 'list') &&
    (block.children ?? []).length > 0
  )
}

/** 非文本块类型：没有 contentEditable，需要 BlockContainer 层面的焦点管理 */
const NON_TEXT_BLOCK_TYPES = new Set([
  'thematic_break', 'math_block', 'image', 'video', 'audio', 'iframe', 'embed',
])

function isNonTextBlock(block: BlockNodeView): boolean {
  return NON_TEXT_BLOCK_TYPES.has(block.type)
}

/** 获取 List 块的 ordered 属性（用于 CSS data 属性） */
function getListOrderedAttr(block: BlockNodeView): string | undefined {
  if (block.type === 'list') return String(listOrdered(block))
  return undefined
}

function setsEqual<T>(a: ReadonlySet<T>, b: ReadonlySet<T>): boolean {
  if (a.size !== b.size) return false
  for (const v of a) if (!b.has(v)) return false
  return true
}

const BlockContainer = memo(function BlockContainer({
  block,
  collapsedIds,
  dragState,
  dragHandlers,
  onToggleCollapse,
  actions,
  listItemDepth,
  ...props
}: BlockContainerProps) {
  const { selectedBlockIds } = props
  const collapsible = isCollapsible(block)
  const collapsed = collapsedIds.has(block.id)
  const selected = selectedBlockIds.has(block.id)
  const isDragging = dragState.draggingBlockId === block.id
  const isDropTarget = dragState.dropTarget?.blockId === block.id
  const nonText = isNonTextBlock(block)
  const childListDepth =
    block.type === 'list'
      ? 0
      : block.type === 'list_item'
        ? (listItemDepth ?? 0) + 1
        : undefined
  const className = [
    'wem-block-container',
    `wem-block-type-${block.type}`,
    collapsible && 'wem-block-collapsible',
    collapsed && 'wem-block-collapsed',
    selected && 'wem-block-selected',
    isDragging && 'wem-block-dragging',
    isDropTarget && 'wem-block-drop-target',
  ]
    .filter(Boolean)
    .join(' ')

  // 非文本块：内容区带 tabIndex 才能用键盘导航和删除
  const contentTabIndex = nonText ? -1 : undefined
  const onContentKeyDown = nonText ? (e: React.KeyboardEvent) => {
      if (e.key === 'Backspace' || e.key === 'Delete') {
        e.preventDefault()
        props.onAction({ type: 'delete', blockId: block.id })
      }
      if (matchEvent(e.nativeEvent, 'nav.prevBlock') || matchEvent(e.nativeEvent, 'nav.prevBlockH')) {
        e.preventDefault()
        props.onAction({ type: 'focus-previous', blockId: block.id })
      }
      if (matchEvent(e.nativeEvent, 'nav.nextBlock') || matchEvent(e.nativeEvent, 'nav.nextBlockH')) {
        e.preventDefault()
        props.onAction({ type: 'focus-next', blockId: block.id })
      }
    } : undefined

  const children = block.children ?? []

  return (
    <div
      className={className}
      data-block-id={block.id}
      data-block-type={block.type}
      data-heading-level={block.type === 'heading' ? headingLevel(block) : undefined}
      data-list-ordered={getListOrderedAttr(block)}
      data-list-depth={block.type === 'list_item' ? listItemDepth ?? 0 : undefined}
      onDragOver={(e) => dragHandlers.onDragOver(e, block.id)}
      onDragLeave={(e) => dragHandlers.onDragLeave(e, block.id)}
      onDrop={(e) => dragHandlers.onDrop(e, block.id)}
      onClick={(e) => {
        const target = e.target as HTMLElement
        // 只响应块自身内容区域的点击，忽略从子块冒泡上来的事件
        // 避免跨块选区结束后 click 落在公共祖先上导致光标跳转
        const ownContent = (e.currentTarget as HTMLElement).querySelector(':scope > .wem-block-content')
        if (ownContent?.contains(target) && !target.closest('[contenteditable], textarea, input, select')) {
          focusBlock(block.id)
        }
      }}
    >
      {/* 放置指示器 — before 位置 */}
      {isDropTarget && dragState.dropTarget?.position === 'before' && (
        <DropIndicator position="before" />
      )}

      <BlockActionLayer
        className="wem-block-content"
        tabIndex={contentTabIndex}
        onKeyDown={onContentKeyDown}
        block={block}
        actions={actions}
        onSelectCancel={props.onCancelBlock}
      >
        <div className="wem-block-editable">
          {/* 块左侧操作区（折叠、拖拽等） — 绝对定位于 editable 左侧，紧贴文字 */}
          <div className="wem-block-gutter" contentEditable={false}>
            {/* + 按钮：在当前块后添加新段落 */}
            {!props.readonly && (
              <button
                className="wem-gutter-btn wem-add-btn"
                onClick={() => props.onAction({ type: 'add-block-after', blockId: block.id })}
                title="添加块"
                tabIndex={-1}
              >
                <Plus className="h-3.5 w-3.5" />
              </button>
            )}
            {collapsible && (
              <button
                className="wem-gutter-btn"
                onClick={() => onToggleCollapse(block.id)}
                title={collapsed ? '展开子块' : '折叠子块'}
              >
                <ChevronRight className={`wem-collapse-arrow ${collapsed ? 'collapsed' : ''} h-3.5 w-3.5`} />
              </button>
            )}
            {/* List 类型切换按钮 */}
            {block.type === 'list' && !props.readonly && (
              <button
                className="wem-gutter-btn wem-list-toggle-btn"
                onClick={() => props.onAction({ type: 'toggle-list-type', blockId: block.id })}
                title={listOrdered(block) ? '切换为无序列表' : '切换为有序列表'}
                tabIndex={-1}
              >
                {listOrdered(block) ? <ListOrdered className="h-3.5 w-3.5" /> : <List className="h-3.5 w-3.5" />}
              </button>
            )}
            {/* 拖拽手柄 */}
            {!props.readonly && (
              <button
                className="wem-gutter-btn wem-drag-handle"
                draggable
                onDragStart={(e) => dragHandlers.onDragStart(e, block.id)}
                onDragEnd={dragHandlers.onDragEnd}
                title="拖拽移动块"
                tabIndex={-1}
              >
                <GripVertical className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
          <EditorErrorBoundary blockId={block.id}>
            <BlockContentRouter
              block={block}
              actions={actions}
              collapsedIds={collapsedIds}
              dragState={dragState}
              dragHandlers={dragHandlers}
              onToggleCollapse={onToggleCollapse}
              {...props}
            />
          </EditorErrorBoundary>
        </div>
      </BlockActionLayer>

      {/* 放置指示器 — after 位置 */}
      {isDropTarget && dragState.dropTarget?.position === 'after' && (
        <DropIndicator position="after" />
      )}

      {/* 子块（折叠时动画收缩） */}
      {children.length > 0 && (
        <div className="wem-block-children-wrapper">
          <div className="wem-block-children">
            {children.map((child) => (
              <BlockContainer
                key={child.id}
                block={child}
                listItemDepth={childListDepth}
                actions={actions}
                collapsedIds={collapsedIds}
                dragState={dragState}
                dragHandlers={dragHandlers}
                onToggleCollapse={onToggleCollapse}
                {...props}
              />
            ))}
          </div>
        </div>
      )}
    </div>
  )
}, (prev, next) => {
  if (prev.block !== next.block) return false
  if (prev.listItemDepth !== next.listItemDepth) return false
  if (prev.readonly !== next.readonly) return false
  if (prev.placeholder !== next.placeholder) return false
  if (!setsEqual(prev.collapsedIds, next.collapsedIds)) return false
  if (!setsEqual(prev.selectedBlockIds, next.selectedBlockIds)) return false
  if (prev.dragState !== next.dragState) return false
  if (prev.dragHandlers !== next.dragHandlers) return false
  if (prev.onToggleCollapse !== next.onToggleCollapse) return false
  if (prev.onContentChange !== next.onContentChange) return false
  if (prev.onAction !== next.onAction) return false
  if (prev.actions !== next.actions) return false
  return true
})

export { BlockContainer }
