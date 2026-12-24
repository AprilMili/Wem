import { useEffect, useRef, useState, useCallback } from 'react'
import { Bold, Italic, Underline, Code, Highlighter, Eraser, Sigma, Link } from 'lucide-react'
import { toggleInlineWrap, wrapLink, domToMarkdown, normalizeInline, removeAllFormats, renderMathInElement, findScrollParent } from '../core/InlineParser'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'

interface InlineToolbarProps {
  onContentChange: (blockId: string, content: string) => void
}

const GROUPS = [
  [
    { key: 'bold', label: '加粗', shortcut: 'Ctrl+B', icon: Bold, command: 'bold', tag: 'strong', altTag: 'b' },
    { key: 'italic', label: '斜体', shortcut: 'Ctrl+I', icon: Italic, command: 'italic', tag: 'em', altTag: 'i' },
    { key: 'underline', label: '下划线', shortcut: 'Ctrl+U', icon: Underline, command: 'underline', tag: 'u' },
  ],
  [
    { key: 'code', label: '行内代码', shortcut: 'Ctrl+E', icon: Code, tag: 'code' },
    { key: 'highlight', label: '高亮', shortcut: 'Ctrl+Shift+H', icon: Highlighter, tag: 'mark' },
  ],
  [
    { key: 'math', label: '行内公式', shortcut: 'Ctrl+M', tag: 'span', className: 'inline-math' },
    { key: 'link', label: '链接', shortcut: '', icon: Link, action: 'link' as const },
  ],
  [
    { key: 'clear', label: '清除样式', shortcut: 'Ctrl+\\', icon: Eraser, action: 'clear' as const },
  ],
] as const

type FlatFormat = (typeof GROUPS)[number][number]
const ALL_FORMATS: readonly FlatFormat[] = GROUPS.flat()

const ICON_MAP: Record<string, React.FC<{ size?: number }>> = { math: Sigma }

const TOOLBAR_GAP = 6
const TOOLBAR_HEIGHT = 36

function computeToolbarPos(rect: DOMRect): { top: number; left: number; flipDown: boolean } {
  const flipDown = rect.top < TOOLBAR_HEIGHT + TOOLBAR_GAP + 8
  const top = flipDown ? rect.bottom + TOOLBAR_GAP : rect.top - TOOLBAR_HEIGHT - TOOLBAR_GAP
  const left = rect.left + rect.width / 2
  return { top, left, flipDown }
}

function isFormatActive(
  sel: Selection,
  fmt: FlatFormat,
): boolean {
  if (!('tag' in fmt)) return false
  const tag = fmt.tag
  const altTag = 'altTag' in fmt ? fmt.altTag : undefined
  const className = 'className' in fmt ? fmt.className : undefined
  for (let node: Node | null = sel.anchorNode; node; node = node.parentNode) {
    if (node instanceof HTMLElement) {
      const t = node.tagName.toLowerCase()
      if (t === tag || (altTag && t === altTag)) {
        if (!className || node.classList.contains(className)) return true
      }
      if (node.hasAttribute('contenteditable')) break
    }
  }
  return false
}

export function InlineToolbar({ onContentChange }: InlineToolbarProps) {
  const [visible, setVisible] = useState(false)
  const [activeFormats, setActiveFormats] = useState<Set<string>>(new Set())
  const [flipDown, setFlipDown] = useState(false)
  const [pos, setPos] = useState({ top: 0, left: 0 })
  const rootRef = useRef<HTMLElement | null>(null)
  const toolbarRef = useRef<HTMLDivElement>(null)
  const [linkOpen, setLinkOpen] = useState(false)
  const [linkHref, setLinkHref] = useState('https://')
  // 输入框拿到焦点时正文选区会没：打开前留一份，确定时放回去再包链接
  const linkRangeRef = useRef<Range | null>(null)
  const linkEditableRef = useRef<HTMLElement | null>(null)

  useEffect(() => {
    rootRef.current = document.querySelector('.wem-editor-root')
  }, [])

  /** Show toolbar at current selection position */
  const show = useCallback(() => {
    const sel = window.getSelection()
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) return

    const range = sel.getRangeAt(0)
    const root = rootRef.current
    if (!root || !root.contains(range.commonAncestorContainer)) return

    // 跳过 CM6 代码块内的选区
    const commonEl = range.commonAncestorContainer instanceof HTMLElement
      ? range.commonAncestorContainer
      : range.commonAncestorContainer.parentElement
    if (commonEl?.closest('.cm-editor')) return

    const anchorEl = sel.anchorNode instanceof HTMLElement ? sel.anchorNode : sel.anchorNode?.parentElement
    const focusEl = sel.focusNode instanceof HTMLElement ? sel.focusNode : sel.focusNode?.parentElement
    const anchorEdit = anchorEl?.closest('[contenteditable="true"]')
    const focusEdit = focusEl?.closest('[contenteditable="true"]')
    if (!anchorEdit || anchorEdit !== focusEdit) return

    const rect = range.getBoundingClientRect()
    if (rect.width < 2) return

    const formats = new Set<string>()
    for (const fmt of ALL_FORMATS) {
      if (isFormatActive(sel, fmt)) formats.add(fmt.key)
    }
    setActiveFormats(formats)

    const { top, left, flipDown } = computeToolbarPos(rect)
    setFlipDown(flipDown)
    setPos({ top, left })
    setVisible(true)
  }, [])

  /** Directly update toolbar position from current selection rect (no React render) */
  const syncPosition = useCallback(() => {
    const el = toolbarRef.current
    if (!el) return false

    const sel = window.getSelection()
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
      el.style.display = 'none'
      return false
    }

    const range = sel.getRangeAt(0)
    const rect = range.getBoundingClientRect()
    const { top, left, flipDown } = computeToolbarPos(rect)
    el.style.display = ''
    el.style.top = `${top}px`
    el.style.left = `${left}px`
    el.classList.toggle('flip-down', flipDown)
    return true
  }, [])

  /** 点链接按钮时记下正文里的选区和可编辑块 */
  const rememberLinkSelection = useCallback(() => {
    const sel = window.getSelection()
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return
    const range = sel.getRangeAt(0)
    const anchorEl = range.commonAncestorContainer instanceof HTMLElement
      ? range.commonAncestorContainer
      : range.commonAncestorContainer.parentElement
    const editable = anchorEl?.closest('[contenteditable="true"]') as HTMLElement | null
    if (!editable) return
    linkRangeRef.current = range.cloneRange()
    linkEditableRef.current = editable
  }, [])

  const handleLinkOpenChange = useCallback((open: boolean) => {
    if (open) {
      rememberLinkSelection()
      setLinkHref('https://')
      setLinkOpen(true)
      return
    }
    setLinkOpen(false)
    linkRangeRef.current = null
    linkEditableRef.current = null
  }, [rememberLinkSelection])

  const applyLink = useCallback(() => {
    const href = linkHref.trim()
    const editable = linkEditableRef.current
    const range = linkRangeRef.current
    handleLinkOpenChange(false)
    if (!href || !editable || !range) return
    const sel = window.getSelection()
    if (!sel) return
    sel.removeAllRanges()
    sel.addRange(range)
    wrapLink(editable, href)
    normalizeInline(editable)
    const blockId = editable.closest('[data-block-id]')?.getAttribute('data-block-id')
    if (blockId) onContentChange(blockId, domToMarkdown(editable))
    show()
  }, [linkHref, handleLinkOpenChange, onContentChange, show])

  useEffect(() => {
    const handleSelectionEnd = () => requestAnimationFrame(() => show())
    const handleSelectionChange = () => {
      if (!rootRef.current?.contains(document.activeElement)) return
      const sel = window.getSelection()
      if (!sel || sel.isCollapsed) setVisible(false)
    }

    document.addEventListener('mouseup', handleSelectionEnd)
    document.addEventListener('selectionchange', handleSelectionChange)
    window.addEventListener('resize', handleSelectionChange)

    const scrollParent = rootRef.current ? findScrollParent(rootRef.current) : null
    const handleScroll = () => {
      if (!toolbarRef.current) return
      const range = window.getSelection()?.getRangeAt(0)
      if (!range) { toolbarRef.current.style.display = 'none'; return }
      const rect = range.getBoundingClientRect()
      const parentRect = scrollParent?.getBoundingClientRect()
      if (parentRect && (rect.bottom < parentRect.top || rect.top > parentRect.bottom)) {
        toolbarRef.current.style.display = 'none'
        return
      }
      syncPosition()
    }
    scrollParent?.addEventListener('scroll', handleScroll, { passive: true })

    return () => {
      document.removeEventListener('mouseup', handleSelectionEnd)
      document.removeEventListener('selectionchange', handleSelectionChange)
      window.removeEventListener('resize', handleSelectionChange)
      scrollParent?.removeEventListener('scroll', handleScroll)
    }
  }, [show, syncPosition])

  const applyFormat = useCallback(
    (fmt: FlatFormat) => {
      const sel = window.getSelection()
      if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return

      const anchorEl = sel.anchorNode instanceof HTMLElement ? sel.anchorNode : sel.anchorNode?.parentElement
      const editable = anchorEl?.closest('[contenteditable="true"]') as HTMLElement | null
      if (!editable) return

      if ('action' in fmt && fmt.action === 'clear') {
        removeAllFormats(editable)
      } else if ('command' in fmt && fmt.command) {
        document.execCommand(fmt.command)
      } else if ('tag' in fmt) {
        toggleInlineWrap(editable, fmt.tag, 'className' in fmt ? fmt.className : undefined)
      }

      if (fmt.key === 'math') renderMathInElement(editable)
      normalizeInline(editable)

      const blockEl = editable.closest('[data-block-id]')
      const blockId = blockEl?.getAttribute('data-block-id')
      if (blockId) onContentChange(blockId, domToMarkdown(editable))

      // Re-sync position + active formats after DOM change
      show()
    },
    [onContentChange, show],
  )

  if (!visible) return null

  return (
    <div
      ref={toolbarRef}
      className={`wem-inline-toolbar${flipDown ? ' flip-down' : ''}`}
      style={{ position: 'fixed', top: pos.top, left: pos.left }}
      onMouseDown={e => e.preventDefault()}
    >
      {GROUPS.map((group, gi) => (
        <div className="wem-inline-toolbar-group" key={gi}>
          {gi > 0 && <div className="wem-inline-toolbar-divider" />}
          {group.map((fmt) => {
            const Icon = ICON_MAP[fmt.key] ?? ('icon' in fmt ? fmt.icon : undefined)
            const isActive = activeFormats.has(fmt.key)
            if ('action' in fmt && fmt.action === 'link') {
              return (
                <Popover key={fmt.key} open={linkOpen} onOpenChange={handleLinkOpenChange}>
                  <PopoverTrigger
                    render={
                      <button
                        className={`wem-inline-toolbar-btn${isActive ? ' active' : ''}`}
                        title="链接"
                        onMouseDown={rememberLinkSelection}
                      />
                    }
                  >
                    <Icon size={15} />
                  </PopoverTrigger>
                  <PopoverContent align="center" side="top" className="w-64 gap-0 p-2">
                    <div className="flex items-center gap-2">
                      <Input
                        autoFocus
                        value={linkHref}
                        placeholder="https://"
                        aria-label="链接地址"
                        onChange={(e) => setLinkHref(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault()
                            applyLink()
                          }
                        }}
                      />
                      <button
                        type="button"
                        className="shrink-0 rounded-sm px-2 py-1 text-xs font-medium hover:bg-foreground/[0.06] disabled:opacity-50 cursor-pointer"
                        disabled={!linkHref.trim()}
                        onClick={applyLink}
                      >
                        确定
                      </button>
                    </div>
                  </PopoverContent>
                </Popover>
              )
            }
            return (
              <button
                key={fmt.key}
                className={`wem-inline-toolbar-btn${isActive ? ' active' : ''}`}
                onMouseDown={e => { e.preventDefault(); applyFormat(fmt) }}
                title={`${fmt.label} ${fmt.shortcut}`}
              >
                <Icon size={15} />
              </button>
            )
          })}
        </div>
      ))}
    </div>
  )
}
