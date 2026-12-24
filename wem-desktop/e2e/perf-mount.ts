/**
 * 单块挂载成本：node e2e/perf-mount.ts（生产构建；WEM_PERF_APP=electron 走 Electron 真机）
 *
 * 「单块挂载 ≤16 ms」这道门量的是把一块从没挂过的重块带进视口时最长的一帧：
 * 1. 造一篇含重块的长笔记（内容同 perfScenario 的 longDoc.ts），打开后先等首屏稳定；
 * 2. 挑几块彼此隔得远的重块（一块挂上不至于把下一块带进余量），逐块一步 scrollIntoView 滚过去，
 *    从这一步起逐帧记 rAF 间隔；
 * 3. 等这一块的真组件出来（代码块 .cm-line、表格 .wem-tableblock）再收三帧停表。
 * 这段里最长的一帧就是这一块的挂载成本——JS 构造、样式、布局、绘制都在同一帧里。
 * 另外从 perfScenario 的挂载探针拿「占位/预览被换下 → 真组件进 DOM」的时长：
 * 它比帧长短，差值就是布局/绘制那一截。
 * 顺带记下滚动前后同一个块的三种高度：占位估计 → 预览 → 真块，看预览有没有把布局撑跳。
 */
import { setTimeout as sleep } from 'node:timers/promises'
import { withWem } from './harness.ts'
import { LONG_DOC_TITLE, composeLongDoc, type LongDocKind } from './longDoc.ts'
import { installMountProbe, preparePerfWorkspace, takeMounts } from './perfScenario.ts'
import { appendBlocksMany, countBlocks, createDocument, openDocInUi, stats } from './editor.ts'

/** 每篇挑几块量 */
const TARGETS = 8
/** 目标块之间至少隔这么多块，免得上一块挂上时把下一块带进余量 */
const TARGET_GAP = 20
/** 真组件出来之后再收几帧：把构造函数之后的第一次量高/绘制也算进去 */
const TAIL_FRAMES = 3

interface MountTarget {
  id: string
  kind: LongDocKind
  expect: 'code' | 'table'
}

interface MountResult {
  frames: number[]
  found: boolean
  /** 滚过去之前的占位高度（页面里量的） */
  idleHeight: number
  /** 预览出现过就记它的高度，没经过预览是 null */
  previewHeight: number | null
  /** 挂上之后真组件的高度 */
  liveHeight: number | null
}

async function measureKind(kind: LongDocKind, w: import('./harness.ts').Wem, workspace: string): Promise<void> {
  const page = w.page
  const { blocks } = composeLongDoc(kind)
  const heavyType = kind === 'code' ? 'code_block' : 'table'
  const heavy = blocks.filter((block) => block.type === heavyType)
  const targets: MountTarget[] = []
  for (let index = 10; index < heavy.length && targets.length < TARGETS; index += Math.max(TARGET_GAP, Math.ceil(heavy.length / TARGETS))) {
    targets.push({
      id: heavy[index]!.id,
      kind,
      expect: kind === 'code' ? 'code' : 'table',
    })
  }
  const total = countBlocks(blocks)
  const { docId } = await createDocument(w, `${LONG_DOC_TITLE[kind]}·挂载`)
  await appendBlocksMany(w, workspace, docId, blocks)
  await openDocInUi(page, `${LONG_DOC_TITLE[kind]}·挂载`, total)
  await sleep(500)
  await takeMounts(page) // 首屏挂的几块不算进单块样本

  console.log(`\n══ ${LONG_DOC_TITLE[kind]}（${kind === 'code' ? '代码块' : '表格'}）单块挂载 ══`)
  const frameCosts: number[] = []
  const latchCosts: number[] = []
  for (const target of targets) {
    const result = await page.evaluate(measureMountInPage, target.id, target.expect, TAIL_FRAMES)
    const mounts = (await takeMounts(page)).filter((mount) => mount.id === target.id)
    const latch = mounts.length === 0 ? Number.NaN : Math.max(...mounts.map((mount) => mount.ms))
    if (!result.found) {
      console.log(`        ${target.id}：10 秒内没挂上（最长帧 ${Math.max(...result.frames).toFixed(0)} ms）`)
      continue
    }
    const worst = Math.max(...result.frames)
    frameCosts.push(worst)
    latchCosts.push(latch)
    const heights = `占位 ${result.idleHeight.toFixed(1)}${result.previewHeight === null ? '' : ` → 预览 ${result.previewHeight.toFixed(1)}`} → 真块 ${result.liveHeight === null ? '?' : result.liveHeight.toFixed(1)} px`
    console.log(
      `        ${target.id}：最长帧 ${worst.toFixed(0)} ms（共 ${result.frames.length} 帧），探针 ${Number.isNaN(latch) ? '（没记到）' : `${latch.toFixed(0)} ms`}；${heights}`,
    )
  }
  console.log(`  最长帧（挂载成本）：${stats(frameCosts)}`)
  console.log(`  探针（占位/预览换下 → 真组件进 DOM）：${stats(latchCosts)}`)
}

await withWem(
  async (w) => {
    const { workspace } = await preparePerfWorkspace(w)
    await installMountProbe(w.page)
    for (const kind of ['code', 'table'] as const) await measureKind(kind, w, workspace)
  },
  { renderer: 'prod', app: process.env['WEM_PERF_APP'] === 'electron' ? 'electron' : 'browser' },
)

// ─── 页面侧 ────────────────────────────────────────────────────────

/** 滚到这一块并逐帧记间隔，直到它的真组件出来（再收几帧）；最长的一帧就是这一块的挂载成本 */
function measureMountInPage(id: string, expect: 'code' | 'table', tailFrames: number): Promise<MountResult> {
  return new Promise((resolve) => {
    const el = document.querySelector(`[data-block-id="${id}"]`)
    if (el === null) throw new Error(`页面上没有块 ${id}`)
    const content = (): Element | null => document.querySelector(`[data-block-id="${id}"] > .wem-block-content`)
    const idleSlot = content()?.querySelector('[data-heavy-placeholder]') ?? null
    const idleHeight = idleSlot === null ? 0 : idleSlot.getBoundingClientRect().height
    let previewHeight: number | null = null
    const readPreview = (): void => {
      if (previewHeight !== null) return
      const preview = content()?.querySelector('.wem-heavy-preview') ?? null
      if (preview !== null) previewHeight = preview.getBoundingClientRect().height
    }
    const ready = (): boolean => {
      const body = content()
      if (body === null) return false
      return expect === 'code' ? body.querySelector('.cm-line') !== null : body.querySelector('.wem-tableblock') !== null
    }
    const liveHeight = (): number | null => {
      const real = content()?.querySelector('.wem-codeblock, .wem-tableblock') ?? null
      return real === null ? null : real.getBoundingClientRect().height
    }
    const frames: number[] = []
    let last = performance.now()
    let tail = -1
    const deadline = last + 10_000
    const tick = (now: number): void => {
      frames.push(now - last)
      last = now
      readPreview()
      if (tail < 0 && ready()) tail = tailFrames
      if (tail > 0) tail -= 1
      if ((tail === 0) || now > deadline) {
        resolve({ frames, found: tail === 0, idleHeight, previewHeight, liveHeight: tail === 0 ? liveHeight() : null })
        return
      }
      requestAnimationFrame(tick)
    }
    el.scrollIntoView({ block: 'center', behavior: 'instant' })
    requestAnimationFrame(tick)
  })
}
