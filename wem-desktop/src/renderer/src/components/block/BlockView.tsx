/**
 * BlockView：一块的渲染器。块数据加主题变成 DOM，无状态、无副作用、不读 store。
 *
 * 能力由调用方声明（features）：editing 时用可编辑的实现（代码块是 CodeMirror，表格是可编辑表格），
 * 否则是静态实现。分支只看能力，不看「这是对话还是笔记」。可编辑的实现要改自己，回调从
 * EditableLayer 的上下文来；主题（折不折行这类）从 BlockTheme 来。
 *
 * 文本块（段落、标题、列表项、引用）现在只有静态实现：它们在编辑器里还是 useTextBlock 那套，
 * 编辑器目前只把代码块和表格交给这里。全部搬过来是下一步，见 docs/06-clients/desktop/05-block-renderer.md。
 */
import { memo } from 'react'
import type { BlockNodeView } from '@/types/knowledge'
import { UnknownBlock } from '../editor/blocks/UnknownBlock'
import { BlockquoteView } from './views/BlockquoteView'
import type { BlockDecorator } from './BlockTreeView'
import { CalloutView } from './views/CalloutView'
import { CodeBlockView } from './views/CodeBlockView'
import { HeadingView } from './views/HeadingView'
import { ImageView } from './views/ImageView'
import { ListView } from './views/ListView'
import { ListItemView } from './views/ListItemView'
import { MathView } from './views/MathView'
import { ParagraphView } from './views/ParagraphView'
import { TableView } from './views/TableView'
import { ThematicBreakView } from './views/ThematicBreakView'

export interface BlockFeatures {
  /** 可编辑：代码块用 CodeMirror，表格可改格子。需要外面有 EditableLayer */
  editing: boolean
  /** 流式中：只有尾块在变。渲染器据此只给尾块换 key（二期接流式时用，现在没有调用方开它） */
  streaming: boolean
}

export const BlockView = memo(function BlockView({
  block,
  features,
  decorate,
}: {
  block: BlockNodeView
  features: BlockFeatures
  /** 嵌套的子块也要包的那一层（见 BlockTreeView），容器类的块把它往下传 */
  decorate?: BlockDecorator
}) {
  switch (block.type) {
    case 'paragraph':
      return <ParagraphView block={block} />
    case 'heading':
      return <HeadingView block={block} />
    case 'code_block':
      return <CodeBlockView block={block} features={features} />
    case 'math_block':
      return <MathView block={block} />
    case 'list':
      return <ListView block={block} features={features} decorate={decorate} />
    case 'list_item':
      return <ListItemView block={block} features={features} decorate={decorate} />
    case 'blockquote':
      return <BlockquoteView block={block} features={features} decorate={decorate} />
    case 'callout':
      return <CalloutView block={block} />
    case 'table':
      return <TableView block={block} features={features} />
    case 'thematic_break':
      return <ThematicBreakView />
    case 'image':
      return <ImageView block={block} />
    default:
      return <UnknownBlock block={block} />
  }
})
