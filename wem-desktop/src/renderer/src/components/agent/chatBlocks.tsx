/**
 * 消息块的渲染原语 —— 用户气泡、助手正文、工具结果共用一套
 *
 * 一个块一个组件并 memo：流式追加只替换最后一个块对象，其余块身份不变，
 * 历史消息的长正文不会因为末尾多了一个 token 就重解析 markdown。
 */
import { memo, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from 'react'
import { Copy, FileImage } from 'lucide-react'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import rehypeHighlight from 'rehype-highlight'
import { BlockActionLayer, type BlockAction as BlockLayerAction } from '@/components/block/BlockActionLayer'
import { BlockThemeProvider, type BlockTheme } from '@/components/block/BlockTheme'
import { BlockTreeView, type BlockDecorator } from '@/components/block/BlockTreeView'
import { blockSource, markdownToBlocks, rootBlockOf } from '@/components/block/markdownToBlocks'
import { ContextMenu, ContextMenuTrigger } from '@/components/ui/context-menu'
import { useFolderStore } from '@/stores/folderStore'
import { useSettingsStore } from '@/stores/settingsStore'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { Block } from '@/stores/chat'
import { markdownOfSelection, selectedBlocks, type BlockSelection } from './blockSelection'
import { ImageBlockMenuContent } from './messageContextMenu'

/**
 * 文本按在哪说话分四种：
 * markdown = 还在流式的助手正文（ReactMarkdown，二期换掉），blocks = 已结束的助手正文
 * （解析成 wemd 块树，用 BlockView 画，每块包一层 BlockActionLayer，选中的单位是块不是字符），
 * plain = 用户原话（保留换行，不解析），mono = 工具输出（等宽、按行）。
 */
export type BlockMode = 'markdown' | 'blocks' | 'plain' | 'mono'

const Prose = memo(function Prose({ text }: { text: string }) {
  return (
    // 不用 typography 插件的 prose：这份工程没接 @plugin，那些类名是空的，段落之间会没有缝
    <div className="text-base leading-relaxed [&>*:first-child]:mt-0 [&>*:last-child]:mb-0 [&_p]:my-2 [&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5 [&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5 [&_blockquote]:my-2 [&_blockquote]:border-l-2 [&_blockquote]:border-border [&_blockquote]:pl-3 [&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:bg-code-bg [&_pre]:p-3 [&_code]:font-mono [&_code]:text-xs [&_a]:text-primary [&_a]:underline">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={[rehypeHighlight]}>
        {text}
      </ReactMarkdown>
    </div>
  )
})

/** 对话里的块一律只读（可编辑的实现只在笔记编辑器里） */
const STATIC_FEATURES = { editing: false }
/** 一句提示停留的时间 */
const NOTICE_MS = 2500

/**
 * 已结束的助手正文：先解析成块树，再用块渲染器画。解析只在文字变了时做一次；
 * 折不折行跟着笔记的设置走，图片按工作台文件夹解析，渲染器自己不读 store。
 * 每块（嵌套的也算）包一层 BlockActionLayer：悬浮时亮底色、右上角两个动作、右键菜单。
 *
 * 两种选区并存，靠手势分：在文字上拖是浏览器自己的字符级选区（能选半个词、双击选词、Ctrl+C 复制文字）；
 * 按块左侧的拖柄、或 Shift+单击，是块级选中（单击整块、按住拖动按块扩，嵌套的块归它所属的顶层块），
 * Ctrl+C 复制选中块的 Markdown 源码，一块都没选复制整条回复。在文字上按下会把块级选中清掉。
 */
const Blocks = memo(function Blocks({ text }: { text: string }) {
  const blocks = useMemo(() => markdownToBlocks(text), [text])
  const containerRef = useRef<HTMLDivElement>(null)
  const [selection, setSelection] = useState<BlockSelection | null>(null)
  // 按住拖动中：移到别的块上就扩选区，松开鼠标结束
  const dragging = useRef(false)
  const codeWrap = useSettingsStore((state) => state.settings.editor.codeBlockWrap)
  const dir = useFolderStore((state) => state.dir)
  const theme = useMemo<BlockTheme>(() => ({ codeWrap, imageBase: { kind: 'folder', dir } }), [codeWrap, dir])

  const [notice, setNotice] = useState<string | null>(null)
  const notify = useCallback((message: string) => setNotice(message), [])
  useEffect(() => {
    const release = () => {
      dragging.current = false
    }
    window.addEventListener('mouseup', release)
    return () => window.removeEventListener('mouseup', release)
  }, [])
  useEffect(() => {
    if (notice === null) return
    const timer = setTimeout(() => setNotice(null), NOTICE_MS)
    return () => clearTimeout(timer)
  }, [notice])

  const actions = useMemo<BlockLayerAction[]>(
    () => [
      { id: 'copy-markdown', label: '复制 Markdown', icon: <Copy />, run: (block) => void copyMarkdown(block, notify) },
    ],
    [notify],
  )
  const selectedIds = useMemo(() => new Set(selectedBlocks(blocks, selection).map((block) => block.id)), [blocks, selection])

  // 顶层块的下标：嵌套的块归它所属的顶层块，选中的永远是一串顶层块
  const indexOfRoot = useCallback((block: BlockNodeView) => blocks.indexOf(rootBlockOf(block)), [blocks])
  const startSelection = useCallback(
    (block: BlockNodeView, { shiftKey }: { shiftKey: boolean }) => {
      const index = indexOfRoot(block)
      if (index < 0) return
      dragging.current = true
      // 焦点挪进容器，之后的 Ctrl+C、Escape 才会落到这里
      containerRef.current?.focus({ preventScroll: true })
      setSelection((previous) =>
        shiftKey && previous ? { anchor: previous.anchor, extent: index } : { anchor: index, extent: index },
      )
    },
    [indexOfRoot],
  )
  const extendSelection = useCallback(
    (block: BlockNodeView) => {
      if (!dragging.current) return
      const index = indexOfRoot(block)
      if (index >= 0) setSelection((previous) => (previous ? { ...previous, extent: index } : previous))
    },
    [indexOfRoot],
  )
  const cancelSelection = useCallback(() => setSelection(null), [])
  // 文字上一旦拖出字符级选区，块级选中就让位
  useEffect(() => {
    const onSelectionChange = () => {
      const native = window.getSelection()
      if (native && !native.isCollapsed && native.anchorNode && containerRef.current?.contains(native.anchorNode)) {
        setSelection(null)
      }
    }
    document.addEventListener('selectionchange', onSelectionChange)
    return () => document.removeEventListener('selectionchange', onSelectionChange)
  }, [])
  const copySelection = useCallback(() => {
    const chosen = selectedBlocks(blocks, selection).length
    void navigator.clipboard
      .writeText(markdownOfSelection(blocks, selection, text))
      .then(() => notify(chosen > 0 ? `已复制 ${chosen} 块` : '已复制整条回复'), () => notify('复制失败'))
  }, [blocks, selection, text, notify])
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const command = event.ctrlKey || event.metaKey
    if (command && event.key.toLowerCase() === 'c') {
      // 有字符级选区就让浏览器自己复制选中的文字
      const native = window.getSelection()
      if (native && !native.isCollapsed && native.anchorNode && containerRef.current?.contains(native.anchorNode)) return
      event.preventDefault()
      copySelection()
    } else if (command && event.key.toLowerCase() === 'a') {
      // 全选也是按块：整条回复的顶层块都选中
      event.preventDefault()
      setSelection({ anchor: 0, extent: Math.max(blocks.length - 1, 0) })
    } else if (event.key === 'Escape') {
      setSelection(null)
    }
  }

  const decorate = useMemo<BlockDecorator>(
    () => (block, view) => (
      <BlockActionLayer
        block={block}
        actions={actions}
        // 列表项的块就是 li 本身（标记在盒子外面），列表块的左边距给标记让位
        as={block.type === 'list_item' ? 'li' : 'div'}
        className={block.type === 'list_item' ? 'wem-list-item' : block.type === 'list' ? 'wem-blocks-list-block' : undefined}
        selected={selectedIds.has(rootBlockOf(block).id)}
        onSelectStart={(options) => startSelection(block, options)}
        onSelectExtend={() => extendSelection(block)}
        onSelectCancel={cancelSelection}
      >
        {view}
      </BlockActionLayer>
    ),
    // 选区变了要重画哪些块选中，所以 selectedIds 在依赖里
    [actions, selectedIds, startSelection, extendSelection, cancelSelection],
  )

  return (
    <div
      className="wem-blocks"
      ref={containerRef}
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onMouseDown={(event: MouseEvent<HTMLDivElement>) => {
        // 点在块与块的空隙上：清掉选区
        if (event.target === event.currentTarget) setSelection(null)
      }}
    >
      <BlockThemeProvider theme={theme}>
        <BlockTreeView blocks={blocks} features={STATIC_FEATURES} decorate={decorate} />
      </BlockThemeProvider>
      {notice && (
        <div
          role="status"
          className="fixed bottom-6 left-1/2 z-50 -translate-x-1/2 rounded-md border border-border-subtle bg-surface-raised px-3 py-1.5 text-xs text-foreground shadow-md"
        >
          {notice}
        </div>
      )}
    </div>
  )
})

/** 复制这块在原文里的 Markdown；不是解析来的块退回它的正文 */
async function copyMarkdown(block: BlockNodeView, notify: (message: string) => void): Promise<void> {
  try {
    await navigator.clipboard.writeText(blockSource(block) ?? block.content ?? '')
    notify('已复制')
  } catch {
    notify('复制失败')
  }
}

const Plain = memo(function Plain({ text }: { text: string }) {
  return <p className="text-base text-foreground whitespace-pre-wrap leading-relaxed">{text}</p>
})

const Mono = memo(function Mono({ text }: { text: string }) {
  return <div className="text-xs font-mono whitespace-pre-wrap">{text}</div>
})

/** 图片占位卡：协议只给路径（没有尺寸），所以标题用文件名，悬停看全路径 */
const ImageBlock = memo(function ImageBlock({ path }: { path: string }) {
  const name = path.split(/[\\/]/).pop() || path
  return (
    <ContextMenu>
      <ContextMenuTrigger
        render={
          <div
            tabIndex={-1}
            className="inline-flex items-center gap-2 rounded-md bg-muted/40 px-2 py-1 text-xs text-muted-foreground outline-none"
            title={path}
          />
        }
      >
        <FileImage className="h-3 w-3 shrink-0" />
        <span className="max-w-56 truncate">{name}</span>
        <span className="shrink-0 text-muted-foreground">图片</span>
      </ContextMenuTrigger>
      <ImageBlockMenuContent path={path} />
    </ContextMenu>
  )
})

/** 不认识的块：摊出原始 JSON，宁可难看也不静默少一段 */
const RawBlock = memo(function RawBlock({ blockType, json }: { blockType: string; json: string }) {
  return (
    <div className="rounded-md bg-muted/40 px-2 py-1">
      <div className="text-xs text-muted-foreground">{blockType}（本版本不认识的块）</div>
      <div className="text-xs font-mono whitespace-pre-wrap break-all text-muted-foreground">
        {json.length > 2000 ? json.slice(0, 2000) + '…' : json}
      </div>
    </div>
  )
})

export const BlockView = memo(function BlockView({
  block,
  mode,
}: {
  block: Block
  mode: BlockMode
}) {
  switch (block.kind) {
    case 'text':
      if (mode === 'mono') return <Mono text={block.text} />
      if (mode === 'blocks') return <Blocks text={block.text} />
      return mode === 'plain' ? <Plain text={block.text} /> : <Prose text={block.text} />
    case 'thinking':
      // assistant 行会把思考块抽到折叠区，走到这里只剩「别的消息里混了思考」这种边角
      return <Plain text={block.text} />
    case 'image':
      return <ImageBlock path={block.path} />
    case 'raw':
      return <RawBlock blockType={block.blockType} json={block.json} />
    case 'tool-ref':
      // 工具卡片是列表里独立的一行，这个块只记调用位置，本身没有可见内容
      return null
  }
})
