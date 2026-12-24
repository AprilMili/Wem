/**
 * TabNewMenu — 标签条上的「+」小菜单：新建对话 / 新建终端
 *
 * 触发器 28px 图标钮，菜单两行 28px。键盘可达：打开时焦点落到第一个可用项，↑↓ 循环、
 * Home / End 到首尾、Enter / 空格执行、Esc 关闭并把焦点还给触发器。没有工作台时终端项
 * 禁用并在行尾说明原因。
 */

import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { MessageSquare, Plus, SquareTerminal } from 'lucide-react'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

interface NewTabItem {
  id: 'chat' | 'terminal'
  label: string
  icon: typeof MessageSquare
  disabled: boolean
  hint?: string
}

export function TabNewMenu({
  terminalDisabled,
  terminalDisabledHint,
  onNewChat,
  onNewTerminal,
}: {
  terminalDisabled: boolean
  terminalDisabledHint: string
  onNewChat(): void
  onNewTerminal(): void
}) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)

  const items: NewTabItem[] = [
    { id: 'chat', label: '新建对话', icon: MessageSquare, disabled: false },
    {
      id: 'terminal',
      label: '新建终端',
      icon: SquareTerminal,
      disabled: terminalDisabled,
      ...(terminalDisabled ? { hint: terminalDisabledHint } : {}),
    },
  ]

  const enabledRows = (): HTMLButtonElement[] =>
    Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])

  useEffect(() => {
    if (!open) return
    enabledRows()[0]?.focus()
  }, [open])

  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.key === 'Escape') {
      event.preventDefault()
      setOpen(false)
      trigger.current?.focus()
      return
    }
    const rows = enabledRows()
    const current = rows.indexOf(document.activeElement as HTMLButtonElement)
    let next = -1
    if (event.key === 'ArrowDown') next = current + 1
    else if (event.key === 'ArrowUp') next = current - 1
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = rows.length - 1
    else return
    event.preventDefault()
    if (rows.length > 0) rows[((next % rows.length) + rows.length) % rows.length]?.focus()
  }

  const choose = (id: NewTabItem['id']): void => {
    setOpen(false)
    if (id === 'chat') onNewChat()
    else onNewTerminal()
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        ref={trigger}
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label="新建标签"
        title="新建标签"
        className="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring aria-expanded:bg-accent aria-expanded:text-foreground"
      >
        <Plus className="size-4 shrink-0" aria-hidden="true" />
      </PopoverTrigger>
      <PopoverContent
        align="end"
        side="bottom"
        sideOffset={4}
        className="w-56 gap-0 overflow-hidden rounded-md bg-surface-raised p-0 shadow-md"
      >
        <div ref={menu} role="menu" aria-label="新建标签" onKeyDown={onMenuKeyDown} className="p-1">
          {items.map((item) => {
            const Icon = item.icon
            return (
              <button
                key={item.id}
                type="button"
                role="menuitem"
                disabled={item.disabled}
                title={item.hint}
                onClick={() => choose(item.id)}
                className="flex h-7 w-full items-center gap-2 rounded-sm px-2 text-left text-sm text-foreground outline-none transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:text-subtle-foreground disabled:hover:bg-transparent"
              >
                <Icon className="size-4 shrink-0" aria-hidden="true" />
                <span className="min-w-0 flex-1 truncate">{item.label}</span>
                {item.hint !== undefined && (
                  <span className="shrink-0 text-xs text-subtle-foreground">{item.hint}</span>
                )}
              </button>
            )
          })}
        </div>
      </PopoverContent>
    </Popover>
  )
}