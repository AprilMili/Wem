/**
 * 消息块的渲染原语 —— 用户气泡、助手正文、工具结果共用一套
 *
 * 一个块一个组件并 memo：流式追加只替换最后一个块对象，其余块身份不变，
 * 历史消息的长正文不会因为末尾多了一个 token 就重解析 markdown。
 */
import { memo } from 'react'
import { FileImage } from 'lucide-react'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import rehypeHighlight from 'rehype-highlight'
import 'highlight.js/styles/github-dark.css'
import type { Block } from '@/stores/chat-kit'

/**
 * 文本按在哪说话分三种：
 * markdown = 助手正文（富文本），plain = 用户原话（保留换行，不解析），
 * mono = 工具输出（等宽、按行）。
 */
export type BlockMode = 'markdown' | 'plain' | 'mono'

const Prose = memo(function Prose({ text }: { text: string }) {
  return (
    <div className="prose prose-sm dark:prose-invert max-w-none [&>*:first-child]:mt-0 [&>*:last-child]:mb-0 prose-pre:bg-muted prose-pre:rounded-md prose-code:text-xs prose-p:my-1.5">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={[rehypeHighlight]}>
        {text}
      </ReactMarkdown>
    </div>
  )
})

const Plain = memo(function Plain({ text }: { text: string }) {
  return <p className="text-sm text-foreground/90 whitespace-pre-wrap leading-relaxed">{text}</p>
})

const Mono = memo(function Mono({ text }: { text: string }) {
  return <div className="text-[11px] font-mono whitespace-pre-wrap">{text}</div>
})

/** 图片占位卡：协议只给路径（没有尺寸），所以标题用文件名，悬停看全路径 */
const ImageBlock = memo(function ImageBlock({ path }: { path: string }) {
  const name = path.split(/[\\/]/).pop() || path
  return (
    <div
      className="inline-flex items-center gap-1.5 rounded-md border border-border bg-muted/30 px-2 py-1 text-[11px] text-muted-foreground"
      title={path}
    >
      <FileImage className="h-3 w-3 shrink-0" />
      <span className="max-w-[220px] truncate">{name}</span>
      <span className="shrink-0 text-muted-foreground/60">图片</span>
    </div>
  )
})

/** 不认识的块：摊出原始 JSON，宁可难看也不静默少一段 */
const RawBlock = memo(function RawBlock({ blockType, json }: { blockType: string; json: string }) {
  return (
    <div className="rounded-md border border-border/60 bg-muted/20 px-2 py-1">
      <div className="text-[10px] text-muted-foreground/70">{blockType}（本版本不认识的块）</div>
      <div className="text-[11px] font-mono whitespace-pre-wrap break-all text-muted-foreground">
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
