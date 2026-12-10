/**
 * 工具卡片：toolName → 组件 的注册表
 *
 * key 用协议里的工具名（tool_use.name）。没注册的名字吃默认卡，
 * 所以新增工具不会白屏，只是先用通用样式。
 *
 * 注册走显式函数而不是改这张表：将来插件要换某个工具的渲染，
 * 就是拿同一个名字再调一次 registerToolCard（同名覆盖）。
 */
import { memo, type ComponentType } from 'react'
import { ChevronDown, ChevronRight, Loader2 } from 'lucide-react'
import { blocksText, type ToolEntry } from '@/stores/chat-kit'
import { BlockView } from './chatBlocks'

export interface ToolCardProps {
  tool: ToolEntry
  onToggle: (id: string) => void
}

const CARDS = new Map<string, ComponentType<ToolCardProps>>()

/** 注册（或替换）一个工具名的卡片 */
export function registerToolCard(name: string, card: ComponentType<ToolCardProps>): void {
  CARDS.set(name, card)
}

/** 按工具名取卡片；未注册的走默认卡 */
export function toolCardFor(name: string): ComponentType<ToolCardProps> {
  return CARDS.get(name) ?? GenericToolCard
}

/** 折叠头：状态 + 工具名 + 参数摘要。所有卡片共用，卡片只管展开后的结果区 */
const ToolHeader = memo(function ToolHeader({
  tool,
  onToggle,
}: ToolCardProps) {
  return (
    <button
      onClick={() => onToggle(tool.id)}
      className="flex items-center gap-2 text-xs cursor-pointer w-full text-left py-1 px-2 rounded-md hover:bg-accent/40 transition-colors"
    >
      {tool.open ? (
        <ChevronDown className="h-3 w-3 shrink-0 text-muted-foreground" />
      ) : (
        <ChevronRight className="h-3 w-3 shrink-0 text-muted-foreground" />
      )}
      {tool.status === 'running' ? (
        <Loader2 className="h-3 w-3 shrink-0 animate-spin text-yellow-500" />
      ) : (
        <span
          className={`h-1.5 w-1.5 rounded-full shrink-0 ${tool.status === 'done' ? 'bg-green-500' : 'bg-red-500'}`}
        />
      )}
      <span className="font-medium text-foreground/90">{tool.name}</span>
      {tool.argsSummary && (
        <span className="text-muted-foreground text-[11px] truncate font-mono">{tool.argsSummary}</span>
      )}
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
    <div className="text-[10px] text-muted-foreground/70 pt-0.5">
      完整结果已落盘：{artifact.path}（{artifact.original_bytes} 字节）
    </div>
  )
})

/** 默认卡：结果按块渲染（等宽正文 / 图片占位 / 未知块） */
export const GenericToolCard = memo(function GenericToolCard({ tool, onToggle }: ToolCardProps) {
  return (
    <div className="ml-6 group">
      <ToolHeader tool={tool} onToggle={onToggle} />
      {tool.open && (
        <div className="mt-0.5 ml-5 space-y-1">
          {tool.result.length === 0 ? (
            <div className="text-[11px] text-muted-foreground/70">（无输出）</div>
          ) : (
            <div className="max-h-48 overflow-y-auto bg-muted/30 rounded-md p-2 border border-border/50 space-y-1">
              {tool.result.map((block, index) => (
                <BlockView key={index} block={block} mode="mono" />
              ))}
            </div>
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

/** diff 卡：文本块按行着色，超出 200 行截断（完整内容在对话记录里） */
export const DiffToolCard = memo(function DiffToolCard({ tool, onToggle }: ToolCardProps) {
  // 结果里除正文外的块（图片占位等）仍按通用方式显示，只给正文做 diff 着色
  const text = blocksText(tool.result)
  const lines = text.split('\n')
  return (
    <div className="ml-6 group">
      <ToolHeader tool={tool} onToggle={onToggle} />
      {tool.open && (
        <div className="mt-0.5 ml-5 space-y-1">
          <div className="max-h-64 overflow-y-auto bg-muted/30 rounded-md p-2 border border-border/50 text-[11px] font-mono">
            {lines.slice(0, 200).map((line, index) => (
              <div key={index} className={`whitespace-pre-wrap ${diffLineClass(line)}`}>
                {line || ' '}
              </div>
            ))}
            {lines.length > 200 && (
              <div className="text-muted-foreground/60 pt-1">…（截断，完整结果见对话记录）</div>
            )}
          </div>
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
