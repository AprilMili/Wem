/**
 * 工具卡片：toolName → 组件 的注册表
 *
 * key 用协议里的工具名（tool_use.name）。没注册的名字吃默认卡，
 * 所以新增工具不会白屏，只是先用通用样式。
 *
 * 卡片分两层：折叠时只有一行摘要（图标、工具名、参数摘要、耗时、状态点），展开才看细节
 * （参数、结果、落盘说明）。它是正文的「过程细节」，比正文低一档：缩进 24px、字号小一档。
 */
import { memo, useState, type ComponentType, type ReactNode } from 'react'
import { ChevronDown, ChevronRight, Loader2, Wrench } from 'lucide-react'
import { blocksText, type ToolEntry } from '@/stores/chat-kit'
import { BlockView } from './chatBlocks'

export interface ToolCardProps {
  tool: ToolEntry
  onToggle: (id: string) => void
}

const CARDS = new Map<string, ComponentType<ToolCardProps>>()

/** 注册（或替换）一个工具名的卡片 */
function registerToolCard(name: string, card: ComponentType<ToolCardProps>): void {
  CARDS.set(name, card)
}

/** 按工具名取卡片；未注册的走默认卡 */
export function toolCardFor(name: string): ComponentType<ToolCardProps> {
  return CARDS.get(name) ?? GenericToolCard
}

/** 超过这个字符数的结果先收起来，点「查看全文」再铺开 */
const RESULT_PREVIEW_CHARS = 1200
/** diff 卡先显示这么多行 */
const DIFF_PREVIEW_LINES = 200

/** 状态点：运行中琥珀转圈，成功绿点，失败红点——都压着对比度，不抢正文 */
const ToolStatus = memo(function ToolStatus({ tool }: { tool: ToolEntry }) {
  if (tool.status === 'running') return <Loader2 className="h-3 w-3 shrink-0 animate-spin text-amber-500/80" />
  return (
    <span
      className={`h-1.5 w-1.5 rounded-full shrink-0 ${tool.status === 'done' ? 'bg-emerald-500/70' : 'bg-red-500/80'}`}
      title={tool.status === 'done' ? '成功' : '失败'}
    />
  )
})

/** 折叠头：展开箭头 + 工具图标 + 工具名 + 参数摘要（一行截断）+ 耗时 + 状态。所有卡片共用 */
const ToolHeader = memo(function ToolHeader({ tool, onToggle }: ToolCardProps) {
  return (
    <button
      onClick={() => onToggle(tool.id)}
      className="flex items-center gap-1.5 text-xs cursor-pointer w-full text-left py-1 px-1.5 rounded-md hover:bg-accent/40 transition-colors min-w-0"
    >
      {tool.open ? (
        <ChevronDown className="h-3 w-3 shrink-0 text-muted-foreground" />
      ) : (
        <ChevronRight className="h-3 w-3 shrink-0 text-muted-foreground" />
      )}
      <Wrench className="h-3 w-3 shrink-0 text-muted-foreground/70" />
      <span className="font-medium text-foreground/90 shrink-0">{tool.name}</span>
      {tool.argsSummary && (
        <span className="text-muted-foreground/80 text-[11px] truncate font-mono min-w-0">{tool.argsSummary}</span>
      )}
      <span className="ml-auto flex items-center gap-1.5 shrink-0 pl-2">
        <ToolStatus tool={tool} />
      </span>
    </button>
  )
})

/** 落盘引用的说明行：全文在哪，多大 */
const ArtifactLine = memo(function ArtifactLine({
  artifact,
}: {
  artifact: NonNullable<ToolEntry['artifact']>
}) {
  return (
    <div className="text-xs text-muted-foreground/70 pt-1">
      完整结果已落盘：{artifact.path}（{artifact.original_bytes} 字节）
    </div>
  )
})

/** 参数：展开后是等宽 JSON，再点一下才铺开（默认收起，参数长起来会占半屏） */
const ToolParams = memo(function ToolParams({ args }: { args: string }) {
  const [open, setOpen] = useState(false)
  if (!args || args === '{}') return null
  return (
    <div className="text-xs">
      <button
        onClick={() => setOpen((value) => !value)}
        className="text-muted-foreground/70 hover:text-foreground cursor-pointer"
      >
        {open ? '收起参数' : '查看参数'}
      </button>
      {open && (
        <pre className="mt-1 max-h-40 overflow-auto rounded-md bg-muted/30 border border-border/50 p-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap">
          {args}
        </pre>
      )}
    </div>
  )
})

/**
 * 结果框：长结果先收起来（预览一段），点「查看全文」铺开；
 * 失败时没有预览上限、用错误色——错误全文是用户最需要看的
 */
const ResultBox = memo(function ResultBox({
  text,
  error,
  className,
  children,
}: {
  text: string
  error: boolean
  className: string
  children: ReactNode
}) {
  const [expanded, setExpanded] = useState(false)
  const long = !error && text.length > RESULT_PREVIEW_CHARS
  const tone = error ? 'border-destructive/30 bg-destructive/5' : 'border-border/50 bg-muted/30'
  return (
    <div>
      <div
        className={`rounded-md p-2 ${tone} ${className} ${
          long ? (expanded ? 'max-h-72 overflow-y-auto' : 'max-h-48 overflow-hidden') : ''
        }`}
      >
        {children}
      </div>
      {long && (
        <button
          onClick={() => setExpanded((value) => !value)}
          className="text-xs text-muted-foreground/70 hover:text-foreground cursor-pointer pt-1"
        >
          {expanded ? '收起' : '查看全文'}
        </button>
      )}
    </div>
  )
})

/** 默认卡：结果按块渲染（等宽正文 / 图片占位 / 未知块） */
export const GenericToolCard = memo(function GenericToolCard({ tool, onToggle }: ToolCardProps) {
  return (
    <div className="ml-6 group chat-tool">
      <ToolHeader tool={tool} onToggle={onToggle} />
      {tool.open && (
        <div className="mt-1 ml-5 space-y-1">
          <ToolParams args={tool.argsJson} />
          {tool.result.length === 0 ? (
            <div className="text-xs text-muted-foreground/70">{tool.status === 'running' ? '运行中…' : '（无输出）'}</div>
          ) : (
            <ResultBox text={blocksText(tool.result)} error={tool.status === 'error'} className="space-y-1">
              {tool.result.map((block, index) => (
                <BlockView key={index} block={block} mode="mono" />
              ))}
            </ResultBox>
          )}
          {tool.artifact && <ArtifactLine artifact={tool.artifact} />}
        </div>
      )}
    </div>
  )
})

/** unified diff 的行级着色（apply_patch / file_edit） */
function diffLineClass(line: string): string {
  if (line.startsWith('@@')) return 'text-sky-500'
  if (line.startsWith('+++') || line.startsWith('---')) return 'text-foreground/80'
  if (line.startsWith('+')) return 'text-green-600 bg-green-500/10'
  if (line.startsWith('-')) return 'text-red-500 bg-red-500/10'
  return 'text-muted-foreground'
}

/** diff 卡：文本块按行着色；长 diff 先显示前 200 行，点「查看全文」铺开 */
export const DiffToolCard = memo(function DiffToolCard({ tool, onToggle }: ToolCardProps) {
  const [allLines, setAllLines] = useState(false)
  // 结果里除正文外的块（图片占位等）仍按通用方式显示，只给正文做 diff 着色
  const text = blocksText(tool.result)
  const lines = text.split('\n')
  const clipped = lines.length > DIFF_PREVIEW_LINES
  const shown = clipped && !allLines ? lines.slice(0, DIFF_PREVIEW_LINES) : lines
  return (
    <div className="ml-6 group chat-tool">
      <ToolHeader tool={tool} onToggle={onToggle} />
      {tool.open && (
        <div className="mt-1 ml-5 space-y-1">
          <ToolParams args={tool.argsJson} />
          <div
            className={`max-h-64 overflow-y-auto rounded-md p-2 border text-xs font-mono ${
              tool.status === 'error' ? 'border-destructive/30 bg-destructive/5' : 'border-border/50 bg-muted/30'
            }`}
          >
            {shown.map((line, index) => (
              <div key={index} className={`whitespace-pre-wrap ${diffLineClass(line)}`}>
                {line || ' '}
              </div>
            ))}
            {clipped && !allLines && (
              <div className="text-muted-foreground/60 pt-1">…（还有 {lines.length - DIFF_PREVIEW_LINES} 行）</div>
            )}
          </div>
          {clipped && (
            <button
              onClick={() => setAllLines((value) => !value)}
              className="text-xs text-muted-foreground/70 hover:text-foreground cursor-pointer"
            >
              {allLines ? '收起' : '查看全文'}
            </button>
          )}
          {tool.result
            .filter((block) => block.kind !== 'text')
            .map((block, index) => (
              <BlockView key={index} block={block} mode="mono" />
            ))}
          {tool.artifact && <ArtifactLine artifact={tool.artifact} />}
        </div>
      )}
    </div>
  )
})

// 内置卡片表：写在这里就是「这个工具名用这张卡」，别处不再有按名字的分支
registerToolCard('apply_patch', DiffToolCard)
registerToolCard('file_edit', DiffToolCard)
