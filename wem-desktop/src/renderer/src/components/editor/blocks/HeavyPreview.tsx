/**
 * 重块的静态预览：块进到视口上下各一屏的余量里先站这个，等滚动停稳（或者用户点进来）再换真组件。
 *
 * 只有代码块用它：CodeMirror 建一个实例要几十毫秒，落在滚动帧上就是掉帧；这里是一段和 CodeMirror
 * 同样字体、行高的普通文本，滚动中看得见正文，外框和头部跟真块共用一套 CSS，高度贴着占位估计。
 * 表格单表挂载已经压到一帧之内，进余量直接挂真组件，不经过预览。
 */
import { useRef, type MouseEvent, type ReactNode, type RefObject } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { useSettingsStore } from '@/stores/settingsStore'
import { codeLanguage } from '../core/node'
import { getLanguageDisplayName } from './codeblock/cm6-languages'

interface HeavyPreviewProps {
  block: BlockNodeView
  slotRef: RefObject<HTMLDivElement | null>
  /** 点进预览：带上点之前的字数，真块挂好后光标落到那儿 */
  onActivate: (offset: number) => void
}

export function HeavyPreview({ block, slotRef, onActivate }: HeavyPreviewProps): ReactNode {
  const textRef = useRef<HTMLPreElement>(null)
  const wrap = useSettingsStore((state) => state.settings.editor.codeBlockWrap)

  const handleMouseDown = (event: MouseEvent<HTMLDivElement>): void => {
    if (event.button !== 0) return
    const text = textRef.current
    if (text === null) return
    event.preventDefault()
    onActivate(offsetAtPoint(text, event.clientX, event.clientY))
  }

  return (
    <div
      ref={slotRef}
      className="wem-heavy-preview wem-heavy-preview-code"
      data-heavy-placeholder={block.type}
      data-heavy-block={block.id}
      onMouseDown={handleMouseDown}
    >
      <div className="wem-heavy-preview-header">
        <span className="wem-codeblock-lang-label">{getLanguageDisplayName(codeLanguage(block))}</span>
      </div>
      <div className="wem-heavy-preview-editor">
        <pre ref={textRef} className={`wem-heavy-preview-text${wrap ? ' wem-heavy-preview-wrap' : ''}`}>
          {block.content ?? ''}
        </pre>
      </div>
    </div>
  )
}

/**
 * 点到预览里的第几个字之前：按文本节点数、不含换行符算，和 SelectionManager 的
 * setCursorAtTextOffset 是同一个数法（CodeMirror 每行是独立元素，文本节点里没有换行符）。
 */
function offsetAtPoint(text: HTMLElement, x: number, y: number): number {
  const hit = document.caretRangeFromPoint(x, y)
  if (hit === null || !text.contains(hit.startContainer)) return 0
  const before = document.createRange()
  before.selectNodeContents(text)
  before.setEnd(hit.startContainer, hit.startOffset)
  return before.toString().replace(/\n/g, '').length
}