/**
 * 重块（code_block / table）的挂载闸门：占位进到视口上下各一屏以内，才把真组件换上来。
 *
 * 挂上之后不再拆回去：CodeMirror 的状态留住，浏览器的页内查找也还能找到滚过去的正文。
 * 挂上真块后下一帧量一次高度，记进 core/heavy.ts 的实测表并校准这一类块的占位估计。
 */
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { ReactNode } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import {
  heavyContentElement,
  heavyMetricEpoch,
  heavyPlaceholderHeight,
  isHeavyActivated,
  observeNear,
  onActivateHeavy,
  rememberHeavyHeight,
  subscribeHeavyMetric,
} from './core/heavy'

interface HeavyBlockSlotProps {
  block: BlockNodeView
  children: ReactNode
}

export function HeavyBlockSlot({ block, children }: HeavyBlockSlotProps): ReactNode {
  const [activated, setActivated] = useState(() => isHeavyActivated(block.id))
  // 第一个真块挂上后校准了占位估计：占位要按新的数重排高度，不然会差出好几十像素
  useSyncExternalStore(subscribeHeavyMetric, heavyMetricEpoch)
  const placeholderRef = useRef<HTMLDivElement>(null)
  // 挂上那一刻的块（只拿来量高度）：量高度的 effect 只看 activated，正文变了不重量
  const blockRef = useRef(block)
  blockRef.current = block

  useEffect(() => {
    if (activated) return
    const el = placeholderRef.current
    if (el === null) return
    const stopNear = observeNear(el, () => setActivated(true))
    const stopForce = onActivateHeavy(block.id, () => setActivated(true))
    return () => {
      stopNear()
      stopForce()
    }
  }, [activated, block.id])

  useLayoutEffect(() => {
    if (!activated) return
    let observer: ResizeObserver | null = null
    // 真块挂上之后量高度：下一帧量一次，再盯着它的尺寸（表格的单元格 textarea 挂上后才知道自己多高，
    // 代码块折行、行数变了也会变），每次都按当下量到的校准占位估计
    const handle = requestAnimationFrame(() => {
      rememberHeavyHeight(blockRef.current)
      const el = heavyContentElement(block.id)
      if (el === null) return
      observer = new ResizeObserver(() => rememberHeavyHeight(blockRef.current))
      observer.observe(el)
    })
    return () => {
      cancelAnimationFrame(handle)
      observer?.disconnect()
    }
  }, [activated, block.id])

  if (activated) return <>{children}</>
  return (
    <div
      ref={placeholderRef}
      className={`wem-heavy-placeholder wem-heavy-placeholder-${block.type}`}
      data-heavy-placeholder={block.type}
      data-heavy-block={block.id}
      style={{ height: heavyPlaceholderHeight(block) }}
    />
  )
}