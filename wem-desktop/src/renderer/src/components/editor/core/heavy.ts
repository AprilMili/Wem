/**
 * 重块（代码块、表格）的按需挂载：只有快进视口的那些才挂真组件，其余只站一个占位 div。
 *
 * 为什么要：代码块每块一个 CodeMirror 实例（挂载时建 EditorView + 几次 reconfigure，还要强制量一次整页布局），
 * 表格每张 20 个受控 textarea 各自量 scrollHeight，两千块的长笔记一次性全挂实测卡死 5–6 秒（生产构建）。
 * 长笔记里绝大多数重块在屏幕外，滚到跟前再挂，那次挂载只花十来毫秒。
 *
 * 占位高度先按「行数 / 行数 × 每行高度 + 固定部分」估，第一次挂上真块后量出真实高度记下：
 * 同一个块再遇到（本页没卸载过它，只给还没挂的块用）直接用真实高度；同时按量出来的「每行多高、
 * 行以外多高」校准整类块的估计，让后面的占位一次就贴住（误差 ≤ 2 px，滚动条不跳）。
 *
 * ── 模块级表与各自的生命周期 ──
 * - activated：这一篇文档里挂过的重块 id。编辑器实例卸载（换文档）时 resetHeavyBlocks 清空。
 * - activators：占位还挂着时的激活回调。占位卸载时由 onActivateHeavy 返回的撤销删，跟占位同寿。
 * - nearHandlers：占位元素 → 进视口回调。observeNear 返回的撤销删；WeakMap 不拦 GC。
 * - visibleHandlers / settleWaiters：见下面「滚动停稳」一节，只挂不卸的那一段里一直有。
 * - measured：挂上后量到的真实高度，按块 id + 内容指纹。一篇文档一份，resetHeavyBlocks 清空。
 * - metric：按第一个真块校准的「每行多高、行以外多高」。整页共用、跨文档沿用（量的是这台机器的
 *   字体和样式）；metricEpoch/metricListeners 只让占位跟着新校准重排，订阅者在卸载时自己删。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { DEFAULT_TABLE, parseCells } from './tableMarkdown'

// ─── 挂上了没有、什么时候挂 ──────────────────────────────────────

/** 离视口上下各一屏以内就挂（滚到头时下一个屏幕的块已经挂好，不丢帧） */
const NEAR_MARGIN = '100% 0px'

/** 这一篇文档已经挂过的块：只挂不卸（保住 CodeMirror 状态和浏览器页内查找），编辑器卸载时清空 */
const activated = new Set<string>()
/** 占位还挂着时登记「激活我」；focusBlock 这类要立刻跳进去的入口靠它把目标喊醒 */
const activators = new Map<string, () => void>()
const nearHandlers = new WeakMap<Element, () => void>()
let observer: IntersectionObserver | null = null

/** 占位元素进到视口上下各一屏以内时喊一声；返回撤销观察的函数 */
export function observeNear(el: Element, onNear: () => void): () => void {
  nearHandlers.set(el, onNear)
  if (observer === null) {
    observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue
          const onNearEntry = nearHandlers.get(entry.target)
          if (onNearEntry === undefined) continue
          nearHandlers.delete(entry.target)
          observer?.unobserve(entry.target)
          onNearEntry()
        }
      },
      { rootMargin: NEAR_MARGIN },
    )
  }
  observer.observe(el)
  return () => {
    nearHandlers.delete(el)
    observer?.unobserve(el)
  }
}

// ─── 视口里、滚动停稳 ──────────────────────────────────────────────

let visibleObserver: IntersectionObserver | null = null
const visibleHandlers = new WeakMap<Element, (visible: boolean) => void>()

/** 元素在视口里（不带上下各一屏的余量）时通知 true / false；返回撤销观察的函数 */
export function observeVisible(el: Element, onChange: (visible: boolean) => void): () => void {
  visibleHandlers.set(el, onChange)
  if (visibleObserver === null) {
    visibleObserver = new IntersectionObserver((entries) => {
      for (const entry of entries) visibleHandlers.get(entry.target)?.(entry.isIntersecting)
    })
  }
  visibleObserver.observe(el)
  return () => {
    visibleHandlers.delete(el)
    visibleObserver?.unobserve(el)
  }
}

/**
 * 滚动停稳的静默时长：最后一次滚动事件之后这么久没有新滚动才算停稳。
 * 连续滚动时每帧都有 scroll 事件；太短（滚轮一格格之间的空隙）会把滚动中的停顿当成停稳，
 * 又把建 CodeMirror 的那几十毫秒塞回滚动帧里。
 */
const SETTLE_MS = 120

let lastScrollAt = -Infinity
let settleTimer: ReturnType<typeof setTimeout> | null = null
let scrollWatcherInstalled = false
const settleWaiters: Array<() => void> = []

function installScrollWatcher(): void {
  if (scrollWatcherInstalled) return
  scrollWatcherInstalled = true
  // capture 才收得到内层滚动容器（编辑器自己的滚动区）的 scroll；passive 不拖慢滚动
  window.addEventListener(
    'scroll',
    () => {
      lastScrollAt = performance.now()
      if (settleTimer !== null) clearTimeout(settleTimer)
      settleTimer = setTimeout(fireSettle, SETTLE_MS)
    },
    { capture: true, passive: true },
  )
}

/** 一轮只叫醒一个：同时停稳的几块错开成几拍挂，不挤在同一帧里 */
function fireSettle(): void {
  settleTimer = null
  if (performance.now() - lastScrollAt < SETTLE_MS) return
  const next = settleWaiters.shift()
  if (next === undefined) return
  next()
  if (settleWaiters.length > 0) settleTimer = setTimeout(fireSettle, 0)
}

/**
 * 滚动停稳之后叫一次（已经静着——刚打开文档、没人滚过——下一拍就叫）。返回撤销：
 * 预览在滚动里又离开视口时调用方撤掉，免得滚到别处还把它挂上。
 */
export function whenScrollSettled(callback: () => void): () => void {
  installScrollWatcher()
  if (performance.now() - lastScrollAt >= SETTLE_MS) {
    const id = setTimeout(callback, 0)
    return () => clearTimeout(id)
  }
  settleWaiters.push(callback)
  return () => {
    const index = settleWaiters.indexOf(callback)
    if (index >= 0) settleWaiters.splice(index, 1)
  }
}

export function isHeavyActivated(blockId: string): boolean {
  return activated.has(blockId)
}

/** 占位挂载期间登记激活回调，返回撤销登记的函数 */
export function onActivateHeavy(blockId: string, activate: () => void): () => void {
  activators.set(blockId, activate)
  return () => {
    if (activators.get(blockId) === activate) activators.delete(blockId)
  }
}

/**
 * 马上把这块挂上：光标跳进来、大纲点过来、聚焦块之前调它。
 * 占位还没挂（块还没进 DOM）也记下，占位挂上来时直接当已激活。
 */
export function activateHeavyBlock(blockId: string): void {
  if (activated.has(blockId)) return
  activated.add(blockId)
  activators.get(blockId)?.()
}

// ─── 占位高度 ──────────────────────────────────────────────────────

interface Metric {
  /** 每多一行（表里是每一行）多几像素 */
  perUnit: number
  /** 行以外的固定部分：边框、头部、编辑区上下内边距（表的外框内边距） */
  fixed: number
}

// 初值按 editor.css + cm6-theme.ts 的数值：代码块行高 0.9em×1.6 ≈ 23、头部 33 + 编辑区上下 16 + 边框 2；
// 表格一行 内边距 10 + 0.9em×1.5 ≈ 21.6 再加 1px 边框，外框上 28 + 下 18 + 边框 2。
// 只是在「这个页面还没挂过任何一个同类块」时顶一下；挂上第一个真块就按量出来的替换。
const INITIAL_METRIC: Record<'code_block' | 'table', Metric> = {
  code_block: { perUnit: 23, fixed: 51 },
  table: { perUnit: 33, fixed: 48 },
}
const metric: Record<'code_block' | 'table', Metric> = {
  code_block: { ...INITIAL_METRIC.code_block },
  table: { ...INITIAL_METRIC.table },
}
// 估计用的「每行多高、行以外多高」按第一个挂上的真块校准：校准一变，站着的占位要按新数重排高度
let metricEpoch = 0
const metricListeners = new Set<() => void>()

export function subscribeHeavyMetric(listener: () => void): () => void {
  metricListeners.add(listener)
  return () => {
    metricListeners.delete(listener)
  }
}

export function heavyMetricEpoch(): number {
  return metricEpoch
}

/** 校准值变了才喊；值没动不喊，免得挂一块就让所有占位重渲染一遍 */
function setMetric(kind: 'code_block' | 'table', next: Metric): void {
  const current = metric[kind]
  // 布局给的是亚像素；百分之一像素内的抖动不该让所有占位重排，真正的差异远大于 0.01
  if (Math.abs(current.perUnit - next.perUnit) < 0.01 && Math.abs(current.fixed - next.fixed) < 0.01) return
  metric[kind] = next
  metricEpoch += 1
  for (const listener of metricListeners) listener()
}

/** 挂上之后量到的真实高度，key 是块 id + 内容的指纹（正文或属性一改就不算数） */
const measured = new Map<string, number>()

function hashText(text: string): number {
  // 取 djb2 的经典初值 5381（奇素数，便宜且分布够用）：正文压成一个数进指纹，内容改了而长度没变时也能让旧的实测高度作废
  let hash = 5381
  for (let index = 0; index < text.length; index++) hash = ((hash << 5) + hash + text.charCodeAt(index)) | 0
  return hash >>> 0
}

function measuredKey(block: BlockNodeView): string {
  const content = block.content ?? ''
  const props = JSON.stringify(block.props ?? {})
  return `${block.id}|${block.type}|${content.length}|${hashText(content)}|${props}`
}

function countLines(content: string): number {
  let lines = 1
  for (let index = 0; index < content.length; index++) if (content.charCodeAt(index) === 10) lines++
  return lines
}

function countRows(content: string): number {
  return parseCells(content.trim() === '' ? DEFAULT_TABLE : content).length
}

/** 还没挂上的这块占位该多高（像素） */
export function heavyPlaceholderHeight(block: BlockNodeView): number {
  const hit = measured.get(measuredKey(block))
  if (hit !== undefined) return Math.round(hit)
  const content = block.content ?? ''
  const units = block.type === 'table' ? countRows(content) : countLines(content)
  const { perUnit, fixed } = metric[block.type === 'table' ? 'table' : 'code_block']
  return Math.round(fixed + perUnit * units)
}

/** 编辑器卸载（换文档）时清掉属于这一篇的挂载史与实测高度：重开长文档要重新按视口懒挂 */
export function resetHeavyBlocks(): void {
  activated.clear()
  measured.clear()
}

/** 重块真正的组件元素（代码块 / 表格）；带块 id 的选择器和 CSS.escape 只在这里拼 */
export function heavyContentElement(blockId: string): HTMLElement | null {
  const scope = `[data-block-id="${CSS.escape(blockId)}"] > .wem-block-content`
  return document.querySelector<HTMLElement>(`${scope} .wem-codeblock, ${scope} .wem-tableblock`)
}

/**
 * 真块挂上之后调一次（下一帧里）：量出它的高度记下，并按它校准这一类块的「每行 / 行以外」。
 * 代码块按 0.9em×1.6 行高走，表格的行等宽等高一字一行是第一行数据；格子里的长文字换行会让实际行更高，
 * 那是估计贴不住的地方——花一次挂载就变成实测值了。codeBlockWrap 打开时代码会折行，同样靠实测纠正。
 */
export function rememberHeavyHeight(block: BlockNodeView): void {
  const el = heavyContentElement(block.id)
  if (el === null) return
  if (block.type === 'code_block') {
    const total = el.getBoundingClientRect().height
    if (total <= 0) return
    measured.set(measuredKey(block), total)
    const line = el.querySelector<HTMLElement>('.cm-line')
    const perUnit = line?.getBoundingClientRect().height ?? 0
    if (perUnit > 0) {
      setMetric('code_block', { perUnit, fixed: total - perUnit * countLines(block.content ?? '') })
    }
    return
  }
  const total = el.getBoundingClientRect().height
  if (total <= 0) return
  measured.set(measuredKey(block), total)
  const rows = countRows(block.content ?? '')
  const perUnit = el.querySelector<HTMLElement>('.wem-tableblock-table')?.getBoundingClientRect().height ?? 0
  if (perUnit > 0 && rows > 0) {
    setMetric('table', { perUnit: perUnit / rows, fixed: total - perUnit })
  }
}


