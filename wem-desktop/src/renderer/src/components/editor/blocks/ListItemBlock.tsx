import { Check } from 'lucide-react'
import type { TextBlockProps } from '../core/props'
import { useTextBlock, textBlockEditableProps } from '../hooks/useTextBlock'

/**
 * 列表项块：正文复用 useTextBlock 的文本编辑逻辑，列表标记由 ListBlock 容器用 CSS ::before 画。
 * props.checked 是布尔值时是任务项：旁边一个复选框，点一下切换完成状态。
 */
export function ListItemBlock(props: TextBlockProps) {
  const tb = useTextBlock(props)
  const checked = typeof props.block.props.checked === 'boolean' ? props.block.props.checked : undefined

  return (
    <>
      {checked !== undefined && (
        <button
          type="button"
          role="checkbox"
          aria-checked={checked}
          className={`wem-task-checkbox${checked ? ' checked' : ''}`}
          contentEditable={false}
          tabIndex={-1}
          title={checked ? '标为未完成' : '标为完成'}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => props.onAction({ type: 'update-block', blockId: props.block.id, props: { checked: !checked } })}
        >
          {checked && <Check className="h-2.5 w-2.5" />}
        </button>
      )}
      <div
        ref={tb.ref as React.RefObject<HTMLDivElement>}
        className="wem-list-item"
        {...textBlockEditableProps(tb, props.readonly, props.placeholder || '列表项…')}
      />
    </>
  )
}
