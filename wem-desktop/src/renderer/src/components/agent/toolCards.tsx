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
import { blocksText, type ToolEntry } from '@/stores/chat'
import { Button } from '@/components/ui/button'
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

/** 状态点：运行中转圈、成功点、失败点——都压着对比度，不抢正文 */
const ToolStatus = memo(function ToolStatus({ tool }: { tool: ToolEntry }) {
  if (tool.status === 'running') return <Loader2 className="h-3 w-3 shrink-0 animate-spin text-warning/80" />
  return (
    <span
      className={`h-1.5 w-1.5 rounded-full shrink-0 ${tool.status === 'done' ? 'bg-success/70' : 'bg-danger/80'}`}
      title={tool.status === 'done' ? '成功' : '失败'}
    />
  )
})

/** 折叠头：展开箭头 + 工具图标 + 工具名 + 参数摘要（一行截断）+ 耗时 + 状态。所有卡片共用 */
const ToolHeader = memo(function ToolHeader({ tool, onToggle }: ToolCardProps) {
  return (
    <Button
      variant="ghost"
      size="xs"
      onClick={() => onToggle(tool.id)}
      className="h-auto w-full min-w-0 justify-start gap-1.5 rounded-md px-1.5 py-1 text-left text-xs font-normal"
    >
      {tool.open ? (
        <ChevronDown className="h-3 w-3 shrink-0 text-muted-foreground" />
      ) : (
        <ChevronRight className="h-3 w-3 shrink-0 text-muted-foreground" />
      )}
      <Wrench className="h-3 w-3 shrink-0 text-subtle-foreground" />
      <span className="font-medium text-foreground shrink-0">{tool.name}</span>
      {tool.argsSummary && (
        <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{tool.argsSummary}</span>
      )}
      <span className="ml-auto flex items-center gap-1.5 shrink-0 pl-2">
        <ToolStatus tool={tool} />
      </span>
    </Button>
  )
})

/** 落盘引用的说明行：全文在哪，多大 */
const ArtifactLine = memo(function ArtifactLine({
  artifact,
}: {
  artifact: NonNullable<ToolEntry['artifact']>
}) {
  return (
    <div className="text-xs text-muted-foreground pt-1">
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
      <Button
        variant="ghost"
        size="xs"
        onClick={() => setOpen((value) => !value)}
        className="-ml-1 px-1 text-muted-foreground"
      >
        {open ? '收起参数' : '查看参数'}
      </Button>
      {open && (
        <pre className="mt-1 max-h-40 overflow-auto rounded-md bg-muted/40 p-2 font-mono text-xs leading-relaxed whitespace-pre-wrap">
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
  const tone = error ? 'bg-danger/10' : 'bg-muted/40'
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
        <Button
          variant="ghost"
          size="xs"
          onClick={() => setExpanded((value) => !value)}
          className="-ml-1 mt-1 px-1 text-muted-foreground"
        >
          {expanded ? '收起' : '查看全文'}
        </Button>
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
        <div className="mt-1 space-y-1">
          <ToolParams args={tool.argsJson} />
          {tool.result.length === 0 ? (
            <div className="text-xs text-muted-foreground">{tool.status === 'running' ? '运行中…' : '（无输出）'}</div>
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
  // 增删只靠底色变体说话，文字留在中性档：一屏状态色文字不超过两种
  if (line.startsWith('@@')) return 'text-muted-foreground'
  if (line.startsWith('+++') || line.startsWith('---')) return 'text-muted-foreground'
  if (line.startsWith('+')) return 'bg-success/10 text-foreground'
  if (line.startsWith('-')) return 'bg-danger/10 text-foreground'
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
        <div className="mt-1 space-y-1">
          <ToolParams args={tool.argsJson} />
          <div
            className={`max-h-64 overflow-y-auto rounded-md p-2 text-xs font-mono ${
              tool.status === 'error' ? 'bg-danger/10' : 'bg-muted/40'
            }`}
          >
            {shown.map((line, index) => (
              <div key={index} className={`whitespace-pre-wrap ${diffLineClass(line)}`}>
                {line || ' '}
              </div>
            ))}
            {clipped && !allLines && (
              <div className="text-muted-foreground pt-1">…（还有 {lines.length - DIFF_PREVIEW_LINES} 行）</div>
            )}
          </div>
          {clipped && (
            <Button
              variant="ghost"
              size="xs"
              onClick={() => setAllLines((value) => !value)}
              className="-ml-1 px-1 text-muted-foreground"
            >
              {allLines ? '收起' : '查看全文'}
            </Button>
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
