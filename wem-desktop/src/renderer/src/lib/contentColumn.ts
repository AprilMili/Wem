/**
 * 内容列的水平内边距：对话与文档共用同一套，按所在窗格宽度分档，不封顶。
 *
 * 窗格（ChatView 根节点 / EditorPage 的内容容器）挂 @container，这里的 @min-* 变体量的是窗格宽：
 * 窄 <640px 48px、≥640px 64px、≥1100px 80px（见 index.css 的滚动条槽：8px 稳定槽从右内边距里扣，
 * 滚动区右侧写 40/56/72px，视觉上和左侧 48/64/80px 等距；48px 的最小档也刚好让开左上、右上 28px 的停靠钮）。
 */
export const CONTENT_COLUMN_INSET = 'px-12 @min-[640px]:px-16 @min-[1100px]:px-20'

export const CONTENT_COLUMN_SCROLL_INSET =
  'pl-12 pr-10 @min-[640px]:pl-16 @min-[640px]:pr-14 @min-[1100px]:pl-20 @min-[1100px]:pr-18'