/**
 * 重块（code_block / table）的挂载闸门：占位进到视口上下各一屏以内，才把真组件换上来。
 *
 * 挂上之后不再拆回去：CodeMirror 的状态留住，浏览器的页内查找也还能找到滚过去的正文。
 * 挂上真块后下一帧量一次高度，记进 core/heavy.ts 的实测表并校准这一类块的占位估计。
 *
 * 代码块分两道闸：进余量先换成静态预览（HeavyPreview），等它真进了视口、滚动也停稳了才建 CodeMirror；
 * 点预览、大纲/搜索跳转（focusBlock → activateHeavyBlock）不等停稳，立刻挂。
 */
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { ReactNode } from 'react'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { focusBlock } from './core/SelectionManager'
import {
  heavyContentElement,
  heavyMetricEpoch,
  heavyPlaceholderHeight,
  isHeavyActivated,
  observeNear,
  observeVisible,
  onActivateHeavy,
  rememberHeavyHeight,
  subscribeHeavyMetric,
  whenScrollSettled,
} from './core/heavy'
import { HeavyPreview } from './blocks/HeavyPreview'

interface HeavyBlockSlotProps {
  block: BlockNodeView
  children: ReactNode
}

/** 挂载闸门的三档：视口外只站占位 → 进余量换静态预览 → 真组件（只挂不卸） */
type Stage = 'idle' | 'preview' | 'live'

export function HeavyBlockSlot({ block, children }: HeavyBlockSlotProps): ReactNode {
  const [stage, setStage] = useState<Stage>(() => (isHeavyActivated(block.id) ? 'live' : 'idle'))
  // 第一个真块挂上后校准了占位估计：占位要按新的数重排高度，不然会差出好几十像素
  useSyncExternalStore(subscribeHeavyMetric, heavyMetricEpoch)
  const slotRef = useRef<HTMLDivElement>(null)
  // 挂上那一刻的块（只拿来量高度）：量高度的 effect 只看 stage，正文变了不重量
  const blockRef = useRef(block)
  blockRef.current = block
  // 表格单表挂载已经压到一帧之内，进余量直接挂；代码块的 CodeMirror 几十毫秒，要等滚动停稳
  const hasPreview = block.type === 'code_block'

  useEffect(() => {
    if (stage !== 'idle') return
    // 上一档刚换下来、这一档的激活回调还没登记的空当里被 focusBlock 喊过：别再等
    if (isHeavyActivated(block.id)) {
      setStage('live')
      return
    }
    const el = slotRef.current
    if (el === null) return
    const stopNear = observeNear(el, () => setStage(hasPreview ? 'preview' : 'live'))
    const stopForce = onActivateHeavy(block.id, () => setStage('live'))
    return () => {
      stopNear()
      stopForce()
    }
  }, [stage, block.id, hasPreview])

  useEffect(() => {
    if (stage !== 'preview') return
    if (isHeavyActivated(block.id)) {
      setStage('live')
      return
    }
    const el = slotRef.current
    if (el === null) return
    let stopWaiting: (() => void) | null = null
    const stopVisible = observeVisible(el, (visible) => {
      if (!visible) {
        stopWaiting?.()
        stopWaiting = null
        return
      }
      if (stopWaiting !== null) return
      stopWaiting = whenScrollSettled(() => {
        stopWaiting = null
        setStage('live')
      })
    })
    const stopForce = onActivateHeavy(block.id, () => setStage('live'))
    return () => {
      stopVisible()
      stopWaiting?.()
      stopForce()
    }
  }, [stage, block.id])

  useLayoutEffect(() => {
    if (stage !== 'live') return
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
  }, [stage, block.id])

  if (stage === 'live') return <>{children}</>
  if (stage === 'preview') {
    // 点预览里某个字：立刻挂真块，光标等 CodeMirror 的 contenteditable 出来落到那个字上
    return <HeavyPreview block={block} slotRef={slotRef} onActivate={(offset) => focusBlock(block.id, offset)} />
  }
  return (
    <div
      ref={slotRef}
      className={`wem-heavy-placeholder wem-heavy-placeholder-${block.type}`}
      data-heavy-placeholder={block.type}
      data-heavy-block={block.id}
      style={{ height: heavyPlaceholderHeight(block) }}
    />
  )
}