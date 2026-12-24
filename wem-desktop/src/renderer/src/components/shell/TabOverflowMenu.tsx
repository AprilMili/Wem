/**
 * TabOverflowMenu — 标签条最右端常驻的「全部标签」入口：触发器 + 菜单。
 *
 * 常驻而不是溢出才出现：标签区可用宽因此恒定，不会在第六个标签进来时整条跳一下。
 * 菜单挂在 surface-raised 上，每行 28px：图标、状态点（未保存优先、运行中次之）、标题、
 * 激活行末尾一个 Check；键盘 ↑↓ 循环、Home/End 到首尾、Enter/空格选择、Esc 关闭并把焦点还给触发器。
 */
import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { Check, ChevronDown } from 'lucide-react'
import type { LayoutTab } from '@/layout/windowModel'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { TAB_ICONS, useTabState } from './tabMeta'

function MenuRow({ tab, active, onSelect }: { tab: LayoutTab; active: boolean; onSelect(tabId: string): void }) {
  const { dirty, running } = useTabState(tab)
  const Icon = TAB_ICONS[tab.kind]
  return (
    <button
      type="button"
      role="menuitemradio"
      aria-checked={active}
      title={tab.title}
      onClick={() => onSelect(tab.id)}
      className={`flex h-7 w-full items-center gap-2 rounded-sm px-2 text-left text-sm outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:bg-accent focus-visible:text-foreground focus-visible:outline-2 focus-visible:outline-ring ${
        active ? 'bg-accent font-medium text-foreground' : 'font-normal text-muted-foreground'
      }`}
    >
      <Icon className={`size-4 shrink-0 ${active ? 'text-foreground' : ''}`} aria-hidden="true" />
      {(dirty || running) && (
        <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${dirty ? 'bg-warning' : 'bg-primary'}`} />
      )}
      <span className="min-w-0 flex-1 truncate">{tab.title}</span>
      {active && <Check className="size-3 shrink-0 text-primary" aria-hidden="true" />}
    </button>
  )
}

export function TabOverflowMenu({
  tabs,
  activeTabId,
  onSelect,
}: {
  tabs: LayoutTab[]
  activeTabId: string | null
  onSelect(tabId: string): void
}) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)

  const focusRow = useCallback((index: number): void => {
    const rows = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [])
    if (rows.length === 0) return
    const wrapped = ((index % rows.length) + rows.length) % rows.length
    const row = rows[wrapped]
    row?.focus()
    row?.scrollIntoView({ block: 'nearest' })
  }, [])

  // 打开时焦点落在激活行（没有激活行落第一行）并滚进菜单视野
  useEffect(() => {
    if (!open) return
    const rows = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [])
    if (rows.length === 0) return
    const activeIndex = rows.findIndex((row) => row.getAttribute('aria-checked') === 'true')
    focusRow(activeIndex >= 0 ? activeIndex : 0)
  }, [open, focusRow])

  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    const rows = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [])
    const current = rows.indexOf(document.activeElement as HTMLButtonElement)
    if (event.key === 'Escape') {
      event.preventDefault()
      setOpen(false)
      trigger.current?.focus()
      return
    }
    let next = -1
    if (event.key === 'ArrowDown') next = current + 1
    else if (event.key === 'ArrowUp') next = current - 1
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = rows.length - 1
    else return
    event.preventDefault()
    focusRow(next)
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        ref={trigger}
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={`全部标签（${tabs.length}）`}
        title="全部标签"
        className="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring aria-expanded:bg-accent aria-expanded:text-foreground"
      >
        <ChevronDown className="size-3.5 shrink-0" aria-hidden="true" />
      </PopoverTrigger>
      <PopoverContent
        align="end"
        side="bottom"
        sideOffset={4}
        className="w-60 max-h-80 gap-0 overflow-y-auto rounded-md bg-surface-raised p-0 shadow-md"
      >
        <div ref={menu} role="menu" aria-label="全部标签" onKeyDown={onMenuKeyDown} className="p-1">
          {tabs.map((tab) => (
            <MenuRow
              key={tab.id}
              tab={tab}
              active={tab.id === activeTabId}
              onSelect={(tabId) => {
                setOpen(false)
                onSelect(tabId)
              }}
            />
          ))}
        </div>
      </PopoverContent>
    </Popover>
  )
}