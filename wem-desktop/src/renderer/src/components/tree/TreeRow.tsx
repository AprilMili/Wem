/**
 * 两棵树共用的一行：固定四区 [12px 箭头列][16px 图标][名字 ……][悬停动作]，
 * 每层缩进 16px、不画缩进线；文件行的箭头列留空，名字仍和文件夹行对齐。
 *
 * 三态：悬停 bg-accent/50、选中 bg-accent、键盘焦点走 ring（PaneView 同一写法，不用 outline）。
 * 名字是文件时拆成词干与扩展名：词干 truncate、扩展名 shrink-0，长文件名不会把扩展名截掉。
 * 就地新建/改名时这一行的名字位置换成输入框，Enter 提交、Esc 取消、失焦提交由编辑态回传。
 */

import {
  forwardRef,
  useRef,
  type HTMLAttributes,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from 'react'
import {
  ChevronRight,
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileJson,
  FileText,
  FileTerminal,
  Folder,
  FolderOpen,
} from 'lucide-react'
import { cn } from '@/lib/cn'
import { IconButton } from '@/components/ui/icon-button'
import { fileIconFor } from './fileIcon'
import { splitDisplayName } from './treeName'

export type TreeRowKind = 'folder' | 'file' | 'doc'

export interface TreeInlineEdit {
  value: string
  placeholder: string
  ariaLabel: string
  /** 文件改名默认只选中词干，扩展名留着；文档与新建全选 */
  selectStem?: boolean
  onChange(value: string): void
  onCommit(): void
  onCancel(): void
}

/** 图标用映射表选出来后落成静态 lucide 标签，避免渲染期创建组件 */
function TreeIcon({ kind, name, expanded }: { kind: TreeRowKind; name: string; expanded: boolean }) {
  const className = 'size-4'
  if (kind === 'folder') {
    return expanded ? (
      <FolderOpen aria-hidden="true" className={className} />
    ) : (
      <Folder aria-hidden="true" className={className} />
    )
  }
  if (kind === 'doc') return <FileText aria-hidden="true" className={className} />
  const icon = fileIconFor(name)
  if (icon === FileCode) return <FileCode aria-hidden="true" className={className} />
  if (icon === FileText) return <FileText aria-hidden="true" className={className} />
  if (icon === FileJson) return <FileJson aria-hidden="true" className={className} />
  if (icon === FileImage) return <FileImage aria-hidden="true" className={className} />
  if (icon === FileArchive) return <FileArchive aria-hidden="true" className={className} />
  if (icon === FileTerminal) return <FileTerminal aria-hidden="true" className={className} />
  return <File aria-hidden="true" className={className} />
}

export interface TreeRowProps
  extends Omit<HTMLAttributes<HTMLDivElement>, 'children' | 'onSelect' | 'onClick'> {
  rowId: string
  name: string
  kind: TreeRowKind
  depth: number
  expanded?: boolean
  selected?: boolean
  tabIndex: number
  /** 打开中的文件：行尾一个弱标记；当前激活文件颜色重一点 */
  isOpen?: boolean
  isCurrent?: boolean
  /** 二进制等打不开的条目：置灰 */
  dimmed?: boolean
  /** 拖动目标高亮 */
  dropTarget?: boolean
  dragging?: boolean
  editing?: TreeInlineEdit | null
  actions?: ReactNode
  onActivate?(): void
  onClick?(event: MouseEvent<HTMLDivElement>): void
}

function TreeInlineInput({ edit }: { edit: TreeInlineEdit }) {
  const cancelledRef = useRef(false)
  return (
    <input
      data-tree-edit=""
      aria-label={edit.ariaLabel}
      placeholder={edit.placeholder}
      value={edit.value}
      autoFocus
      spellCheck={false}
      onChange={(event) => edit.onChange(event.target.value)}
      onClick={(event) => event.stopPropagation()}
      onFocus={(event) => {
        if (edit.selectStem === true) {
          const { stem } = splitDisplayName(event.currentTarget.value)
          event.currentTarget.setSelectionRange(0, stem.length)
        } else {
          event.currentTarget.select()
        }
      }}
      onKeyDown={(event: KeyboardEvent<HTMLInputElement>) => {
        event.stopPropagation()
        if (event.key === 'Enter') {
          event.preventDefault()
          edit.onCommit()
        } else if (event.key === 'Escape') {
          event.preventDefault()
          cancelledRef.current = true
          edit.onCancel()
        }
      }}
      onBlur={() => {
        if (cancelledRef.current) return
        edit.onCommit()
      }}
      className="ml-1 h-6 min-w-0 flex-1 rounded-sm border border-border bg-background px-1 text-xs text-foreground outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25"
    />
  )
}

export const TreeRow = forwardRef<HTMLDivElement, TreeRowProps>(function TreeRow(
  {
    rowId,
    name,
    kind,
    depth,
    expanded = false,
    selected = false,
    tabIndex,
    isOpen = false,
    isCurrent = false,
    dimmed = false,
    dropTarget = false,
    dragging = false,
    editing = null,
    actions,
    onActivate,
    onClick,
    className,
    style,
    ...rest
  },
  ref,
) {
  const isFolder = kind === 'folder'
  const parts = kind === 'file' ? splitDisplayName(name) : { stem: name, extension: '' }
  return (
    <div
      ref={ref}
      {...rest}
      role="treeitem"
      // 词干与扩展名是两个块级子元素，读屏器会读成两段；名字由这里整体给
      aria-label={name}
      aria-level={depth + 1}
      aria-selected={selected}
      aria-expanded={isFolder ? expanded : undefined}
      data-tree-row-id={rowId}
      data-tree-expanded={isFolder ? String(expanded) : undefined}
      tabIndex={tabIndex}
      onClick={(event) => {
        onClick?.(event)
        if (!event.defaultPrevented) {
          // 点行就是选中并聚焦它：之后的 ↑↓ / F2 / 类型查找都从这一行出发
          event.currentTarget.focus()
          onActivate?.()
        }
      }}
      style={{ paddingLeft: 8 + depth * 16, ...style }}
      className={cn(
        'group/tree-row relative flex h-7 min-w-0 cursor-default items-center rounded-sm pr-1 text-sm outline-none transition-colors select-none',
        'focus-visible:ring-2 focus-visible:ring-ring',
        selected
          ? 'bg-accent text-accent-foreground'
          : dimmed
            ? 'text-muted-foreground hover:bg-accent/50'
            : 'text-foreground hover:bg-accent/50',
        dropTarget && 'bg-accent/50 ring-2 ring-inset ring-ring',
        dragging && 'opacity-50',
        className,
      )}
    >
      <span className="flex w-3 shrink-0 items-center justify-center">
        {isFolder && (
          <ChevronRight
            aria-hidden="true"
            className={cn(
              'size-3 text-muted-foreground transition-transform',
              expanded && 'rotate-90',
            )}
          />
        )}
      </span>
      <span className="flex w-4 shrink-0 items-center justify-center text-muted-foreground">
        <TreeIcon kind={kind} name={name} expanded={expanded} />
      </span>
      {editing !== null ? (
        <TreeInlineInput edit={editing} />
      ) : (
        <span className="ml-1 flex min-w-0 flex-1 items-baseline">
          <span className="min-w-0 truncate">{parts.stem}</span>
          {parts.extension !== '' && <span className="shrink-0">{parts.extension}</span>}
        </span>
      )}
      {isOpen && (
        <span
          data-open-marker=""
          title="已打开"
          aria-hidden="true"
          className={cn(
            'ml-1 size-1.5 shrink-0 rounded-full',
            isCurrent ? 'bg-primary' : 'bg-muted-foreground/60',
          )}
        />
      )}
      {actions !== undefined && editing === null && (
        <span className="pointer-events-none ml-1 flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover/tree-row:pointer-events-auto group-hover/tree-row:opacity-100 group-focus-within/tree-row:pointer-events-auto group-focus-within/tree-row:opacity-100">
          {actions}
        </span>
      )}
    </div>
  )
})

/** 树里的说明行（空目录、还有更多、撞名红字）：和行同高，缩进跟着所在层级 */
export function TreeHintRow({
  depth,
  tone = 'muted',
  children,
  action,
  title,
}: {
  depth: number
  tone?: 'muted' | 'danger'
  children: ReactNode
  action?: ReactNode
  title?: string
}) {
  return (
    <div
      role="none"
      data-tree-hint={tone}
      title={title}
      style={{ paddingLeft: 8 + depth * 16 + 28 }}
      className={cn(
        'flex h-7 min-w-0 items-center pr-1 text-xs',
        tone === 'danger' ? 'text-danger' : 'text-muted-foreground',
      )}
    >
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {action}
    </div>
  )
}

/** 悬停动作里的 20×20 图标钮：不进 Tab 序列，键盘走 F2 / Delete 与右键菜单 */
export function TreeRowAction({
  label,
  title,
  disabled,
  onClick,
  children,
}: {
  label: string
  title: string
  disabled?: boolean
  onClick(): void
  children: ReactNode
}) {
  return (
    <IconButton
      aria-label={label}
      title={title}
      tabIndex={-1}
      disabled={disabled}
      onClick={(event) => {
        event.stopPropagation()
        onClick()
      }}
    >
      {children}
    </IconButton>
  )
}