/**
 * BlockActionLayer：块的悬浮动作与右键菜单。编辑器和对话共用这一份：淡背景、圆角、按钮位置、
 * 按钮样式、菜单的壳都在这里，动作由调用方给。
 *
 * 包在一块的外面：指针在这块上时给淡背景（嵌套时只亮最里层），右上角浮出带图标的动作，
 * 左侧浮出拖柄，右键列出全部动作。只管悬浮、菜单和块级选中的鼠标事件；拖拽、折叠是 EditableLayer 的事。
 *
 * 块级选中只给对话里的只读块用（给了 onSelectStart 才有拖柄和这套手势），编辑器不给。
 * 对话里两种选区并存，靠手势分：在文字上拖是浏览器自己的字符级选区，这层不管；按拖柄或 Shift+单击
 * 才是块级选中。在文字上按下（不带 Shift）时把块级选中清掉，让位给字符级。
 */
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { ChevronRight, GripVertical } from 'lucide-react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { Button } from '@/components/ui/button'
import { headingLevel } from '../editor/core/node'

export interface BlockActionItem {
  id: string
  label: string
  /** 画在右上角按钮上的图标；没有图标的动作只在右键菜单里 */
  icon?: ReactNode
  /** 菜单右边显示的快捷键提示 */
  shortcut?: string
  /** 危险动作（删除）在菜单里标红 */
  danger?: boolean
  /**
   * 这一步现在做不做得了（有没有选中的文字、这块能不能格式化）。
   * 在菜单打开时求值：返回 false 的项不画，子菜单里一项都不剩时整个子菜单也不画
   */
  when?: (block: BlockNodeView) => boolean
}

/** 一个动作：要么自己能跑，要么是按块算出来的子菜单（「转换为…」要看这块现在是什么） */
export type BlockAction =
  | (BlockActionItem & { run: (block: BlockNodeView) => void; items?: undefined })
  | (BlockActionItem & { items: (block: BlockNodeView) => BlockAction[]; run?: undefined })

interface BlockActionLayerProps {
  block: BlockNodeView
  actions: BlockAction[]
  /** 这一层用什么元素画：列表项要用 li 本身当块（标记画在它的盒子外面，选中底色才盖不到） */
  as?: 'div' | 'li'
  className?: string
  tabIndex?: number
  onKeyDown?: (event: KeyboardEvent<HTMLElement>) => void
  /** 这块是否在块级选区里（对话里的只读块）。选中时整块底色，和笔记里选中块同一个色 */
  selected?: boolean
  /** 在这块上按下鼠标（按在按钮、链接上的不算）：对话从这里开始按块选中，Shift 按下时是扩选区 */
  onSelectStart?: (options: { shiftKey: boolean }) => void
  /** 指针移进这块：对话在按住拖动时把选区扩到这里 */
  onSelectExtend?: () => void
  /** 在这块的文字上按下（不带 Shift）：对话据此清掉块级选中，让位给字符级选区 */
  onSelectCancel?: () => void
  children: ReactNode
}

export function BlockActionLayer({
  block,
  actions,
  as = 'div',
  className,
  tabIndex,
  onKeyDown,
  selected = false,
  onSelectStart,
  onSelectExtend,
  onSelectCancel,
  children,
}: BlockActionLayerProps) {
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null)
  const floating = actions.filter((action) => action.icon !== undefined && action.run !== undefined)
  const Tag = as
  return (
    <Tag
      className={['wem-block-hover', selected && 'wem-block-selected', className].filter(Boolean).join(' ')}
      tabIndex={tabIndex}
      onKeyDown={onKeyDown}
      onMouseDown={(event) => {
        if (event.button !== 0) return
        // 按在按钮和链接上是在用它们，不是在选
        if ((event.target as HTMLElement).closest('button, a, input, textarea')) return
        // Shift+单击是块级范围选：拦下浏览器扩展文字选区的默认动作
        if (event.shiftKey && onSelectStart) {
          event.preventDefault()
          event.stopPropagation()
          onSelectStart({ shiftKey: true })
          return
        }
        // 其余在文字上的按下是字符级选区的开始：清掉块级选中，别拦
        onSelectCancel?.()
      }}
      onMouseEnter={() => onSelectExtend?.()}
      onContextMenu={(event) => {
        event.preventDefault()
        // 嵌套时只开最里层那块的菜单
        event.stopPropagation()
        if (actions.length > 0) setMenu({ x: event.clientX, y: event.clientY })
      }}
    >
      {children}
      {onSelectStart && (
        <div
          className="wem-block-handle"
          // 拖柄上的按下是块级选中：不选字、不挪焦点（焦点由调用方挪进容器）
          onMouseDown={(event) => {
            event.preventDefault()
            event.stopPropagation()
            onSelectStart({ shiftKey: event.shiftKey })
          }}
          title="选中这一块"
        >
          <GripVertical />
        </div>
      )}
      {floating.length > 0 && (
        <div className="wem-block-actions" contentEditable={false}>
          {floating.map((action) => (
            <button
              key={action.id}
              type="button"
              className="wem-gutter-btn wem-block-action"
              title={action.label}
              tabIndex={-1}
              // 不抢焦点和选区：编辑器里点按钮不该把光标弄丢
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => action.run?.(block)}
            >
              {action.icon}
            </button>
          ))}
        </div>
      )}
      {menu && <ActionMenu block={block} actions={actions} at={menu} onClose={() => setMenu(null)} />}
    </Tag>
  )
}

// ─── 菜单 ────────────────────────────────────────────────────────

const BLOCK_TYPE_LABELS: Record<string, string> = {
  paragraph: '段落',
  heading: '标题',
  blockquote: '引用',
  list: '列表',
  list_item: '列表项',
  code_block: '代码块',
  thematic_break: '分隔线',
  math_block: '数学公式',
  table: '表格',
  image: '图片',
  audio: '音频',
  video: '视频',
  callout: '提示框',
}

function ActionMenu({
  block,
  actions,
  at,
  onClose,
}: {
  block: BlockNodeView
  actions: BlockAction[]
  at: { x: number; y: number }
  onClose: () => void
}) {
  const ref = useRef<HTMLDivElement>(null)
  const label = block.type === 'heading' ? `H${headingLevel(block)}` : (BLOCK_TYPE_LABELS[block.type] ?? block.type)
  const [pos, setPos] = useState(at)

  useEffect(() => {
    const onDown = (event: MouseEvent) => {
      if (ref.current && !ref.current.contains(event.target as Node)) onClose()
    }
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    // 延后一拍再听：右键自己那次 mousedown 已经发生，不该把刚开的菜单关掉
    const timer = setTimeout(() => document.addEventListener('mousedown', onDown), 0)
    document.addEventListener('keydown', onKey)
    return () => {
      clearTimeout(timer)
      document.removeEventListener('mousedown', onDown)
      document.removeEventListener('keydown', onKey)
    }
  }, [onClose])

  // 量出菜单实际宽高再夹回视口：写死每行 56px 估高、宽 200px 在窄窗口会把右边的子菜单和底部几项顶出屏幕
  useLayoutEffect(() => {
    const el = ref.current
    if (el === null) return
    const rect = el.getBoundingClientRect()
    const margin = 8
    setPos({
      x: Math.max(margin, Math.min(at.x, window.innerWidth - rect.width - margin)),
      y: Math.max(margin, Math.min(at.y, window.innerHeight - rect.height - margin)),
    })
  }, [at, actions.length])

  // 挂到 body：块的容器带 contain: layout，会成为 fixed 的包含块，菜单的视口坐标会被错当成相对块的坐标
  return createPortal(
    <div
      ref={ref}
      data-slot="block-action-menu"
      className="fixed z-50 bg-surface-raised border border-border-subtle rounded-lg shadow-md py-1 min-w-44"
      style={{ left: pos.x, top: pos.y, maxHeight: 'calc(100vh - 16px)', overflowY: 'auto' }}
    >
      <div className="px-3 py-2 text-xs text-muted-foreground">
        <span className="font-medium text-foreground">{label}</span>
        <span className="ml-2 text-subtle-foreground">{block.id.slice(0, 8)}…</span>
      </div>
      {actions.map((action) => {
        if (action.when !== undefined && !action.when(block)) return null
        if (action.items === undefined) {
          return <MenuItem key={action.id} action={action} block={block} onClose={onClose} />
        }
        const items = action.items(block).filter((item) => item.when?.(block) !== false)
        if (items.length === 0) return null
        return <SubMenu key={action.id} block={block} action={action} items={items} onClose={onClose} />
      })}
    </div>,
    document.body,
  )
}

function SubMenu({
  block,
  action,
  items,
  onClose,
}: {
  block: BlockNodeView
  action: Extract<BlockAction, { items: (block: BlockNodeView) => BlockAction[] }>
  items: BlockAction[]
  onClose: () => void
}) {
  const [open, setOpen] = useState(false)
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null)
  const triggerRef = useRef<HTMLDivElement>(null)
  const popupRef = useRef<HTMLDivElement>(null)
  // 子菜单默认往右展开；贴到视口右边就翻到左边，别被裁掉（贴着触发行的边，不留缝，免得鼠标穿过空隙触发 mouseleave）
  useLayoutEffect(() => {
    if (!open) return
    const trigger = triggerRef.current
    const popup = popupRef.current
    if (trigger === null || popup === null) return
    const t = trigger.getBoundingClientRect()
    const p = popup.getBoundingClientRect()
    const margin = 8
    const fitsRight = t.right + p.width <= window.innerWidth - margin
    setPos({
      left: fitsRight ? t.right : Math.max(margin, t.left - p.width),
      top: Math.max(margin, Math.min(t.top - 4, window.innerHeight - p.height - margin)),
    })
  }, [open, items.length])
  return (
    <div ref={triggerRef} className="relative" onMouseEnter={() => setOpen(true)} onMouseLeave={() => setOpen(false)}>
      <MenuItem action={action} block={block} onClose={onClose} hasSubmenu />
      {open && (
        <div
          ref={popupRef}
          data-slot="block-action-submenu"
          className="fixed z-50 bg-surface-raised border border-border-subtle rounded-lg shadow-md py-1 min-w-36"
          style={pos === null ? { left: 0, top: 0, visibility: 'hidden' } : pos}
        >
          {items.map((item) => (
            <MenuItem key={item.id} action={item} block={block} onClose={onClose} />
          ))}
        </div>
      )}
    </div>
  )
}

/** 菜单里的一行：能跑的动作点了就跑，子菜单那一行只负责展开 */
type MenuItemAction = BlockActionItem & { run?: (block: BlockNodeView) => void }

function MenuItem({
  action,
  block,
  onClose,
  hasSubmenu,
}: {
  action: MenuItemAction
  block: BlockNodeView
  onClose: () => void
  hasSubmenu?: boolean
}) {
  return (
    <Button
      variant="ghost"
      // 不抢焦点与选区：编辑器里右键菜单点的格式要作用在刚才选中的文字上
      onMouseDown={(event) => event.preventDefault()}
      className={`h-auto w-full justify-start gap-2 rounded-none px-3 py-2 text-sm font-normal ${
        action.danger ? 'text-danger hover:bg-danger/10 hover:text-danger' : 'text-foreground'
      }`}
      onClick={() => {
        if (hasSubmenu) return
        action.run?.(block)
        onClose()
      }}
    >
      {action.icon && <span className="wem-block-action-icon">{action.icon}</span>}
      <span className="flex-1 text-left">{action.label}</span>
      {action.shortcut && <span className="ml-4 text-xs text-muted-foreground">{action.shortcut}</span>}
      {hasSubmenu && <ChevronRight className="ml-2 size-3 text-muted-foreground" />}
    </Button>
  )
}
