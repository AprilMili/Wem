/**
 * 长笔记场景的测量本体：打开 / 滚动 / 打字三样，dev 的 editor-perf.ts 和 prod 的 perf-prod.ts 共用。
 *
 * 文档内容在 longDoc.ts（三篇各约两千块），造数据走 blocks.insert_many。
 * 每一篇量：
 * 1. 打开：从在知识库列表里点开到全部块画出来用了多久；这期间主线程上 ≥50 ms 的任务、long-animation-frame 的脚本归因。
 * 2. 滚动：每帧 40 px（2400 px/s）从头滚到尾，rAF 间隔的 avg / p95 / p99 / max，>50 ms 的帧；按视口里有没有代码块 / 表格分组。
 *    滚动中新挂的重块（占位/预览换成真组件）个数和单块挂载耗时也在这一段里量。
 * 3. 打字：在一段已有字的段落开头连上屏 10 次，量 compositionend 到下一帧（处理函数）、渲染那一帧的长度、
 *    发出到页面上看得见（CDP 往返）、停手后多久落盘（300 ms 防抖 + 一次 blocks.update），外加打字期间的 CPU 采样。
 *
 * 浏览器是 headless Edge（没有 GPU，软件光栅）。dev 构建（React 开发版）的数字只能同环境横比，
 * 正式基线用 perf-prod.ts（生产构建）和 perf-electron.ts（Electron 真机）。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import type { Wem } from './harness.ts'
import { LONG_DOC_KINDS, LONG_DOC_TITLE, composeLongDoc, type LongDocKind } from './longDoc.ts'
import {
  adoptPersonalSpace,
  appendBlocksMany,
  attributeTops,
  countBlocks,
  createDocument,
  editorNotice,
  getSnapshot,
  heapAndDom,
  installCaretProbe,
  installInputProbe,
  installPerfObservers,
  longestFrame,
  openDocInUi,
  readDomTree,
  scrollChunk,
  setCaret,
  startFrameRecorder,
  stats,
  stopFrameRecorder,
  takeCaretTrace,
  takeInputProbe,
  takePerf,
  topScripts,
  topSelfTime,
  type CpuProfile,
  type ViewportInfo,
} from './editor.ts'

const SCROLL_PX_PER_SEC = 2_400
const FRAME_MS = 1_000 / 60
const SCROLL_CHUNK_PX = 12_000
const COMMITS = 10
const COMMIT_GAP_MS = 300
const SLOW_FRAME_MS = 50

declare global {
  interface Window {
    __wemMountObserver?: MutationObserver
    __wemMountStarts?: Map<string, { at: number; kind: string }>
    __wemMounts?: HeavyMount[]
  }
}

/** 一个重块从占位/预览被换下到真组件进 DOM 用了多久（perf-mount.ts 也用它量单块挂载） */
export interface HeavyMount {
  id: string
  kind: string
  ms: number
}

/** 按 WEM_PERF_KINDS（逗号分隔的文档种类）只跑几篇，迭代时省掉另外两篇的几分钟 */
export function selectedKinds(): readonly LongDocKind[] {
  const picked = process.env['WEM_PERF_KINDS']?.split(',').map((value) => value.trim())
  if (picked === undefined || picked.length === 0) return LONG_DOC_KINDS
  return LONG_DOC_KINDS.filter((kind) => picked.includes(kind))
}

/** 沙箱工作空间打开成知识库句柄、个人空间指过去、挂上性能观察器 */
export async function preparePerfWorkspace(w: Wem): Promise<{ workspace: string }> {
  // workspaces.init 幂等：没初始化过的沙箱文件夹先建 .wem；workspaces.open 只读，碰上裸文件夹回 -32004
  const { workspace } = await w.rpc<{ workspace: { id: string } }>('workspaces.init', { path: w.workspaceDir })
  await adoptPersonalSpace(w)
  await installPerfObservers(w.page)
  return { workspace: workspace.id }
}

export async function measureLongDoc(w: Wem, workspace: string, kind: LongDocKind): Promise<void> {
  const page = w.page
  console.log(`\n══ ${LONG_DOC_TITLE[kind]} ══`)

  // ─── 造 ───
  const { blocks, paragraphIds } = composeLongDoc(kind)
  const total = countBlocks(blocks)
  const { docId } = await createDocument(w, LONG_DOC_TITLE[kind])
  await appendBlocksMany(w, workspace, docId, blocks)

  // ─── 打开 ───
  await takePerf(page)
  const openMs = await openDocInUi(page, LONG_DOC_TITLE[kind], total)
  await sleep(300)
  const openPerf = await takePerf(page)
  const heap = await heapAndDom(page)
  const longTasks = openPerf.longtasks.map((task) => task.duration)
  console.log(`打开    ${Math.round(openMs)} ms（点击 → ${total} 块都画出来）`)
  console.log(
    `        长任务 ${longTasks.length} 条，合计 ${longTasks.reduce((sum, value) => sum + value, 0).toFixed(0)} ms，最长 ${longTasks.length === 0 ? 0 : Math.max(...longTasks).toFixed(0)} ms`,
  )
  if (openPerf.loafs.length > 0) console.log(`        脚本归因（时长 / 次数）：\n        ${topScripts(openPerf.loafs, 8)}`)
  console.log(
    `        JS 堆 ${heap.heapMb} MB，DOM 元素 ${heap.elements}，CodeMirror 实例 ${heap.codeEditors}，正文高 ${heap.scrollHeight} px`,
  )
  assert.equal(heap.blocks, total, '页面上画出来的块数应等于文档里的块数')
  console.log(`截图    ${await w.shot(`perf-${kind}-top`)}`)

  // ─── 滚动 ───
  await installMountProbe(page)
  await takePerf(page)
  const pxPerFrame = SCROLL_PX_PER_SEC * (FRAME_MS / 1000)
  const frames: number[] = []
  const tops: number[] = []
  for (;;) {
    const chunk = await scrollChunk(page, SCROLL_CHUNK_PX, pxPerFrame)
    // 每段的第一帧隔着一次 CDP 往返，不算
    frames.push(...chunk.frames.slice(1))
    tops.push(...chunk.tops.slice(1))
    if (chunk.atEnd) break
  }
  const scrollPerf = await takePerf(page)
  const mounts = await takeMounts(page)
  const viewports = await attributeTops(page, tops)
  assert.equal(viewports.length, frames.length, '每一帧都该查到视口里的块')
  if (frames.length === 0) throw new Error('滚动一帧都没记到：页面多半在滚动途中被 vite 的热更新重载了')
  const scrolledPx = viewports.at(-1)!.top - viewports[0]!.top
  const scrolledSec = frames.reduce((sum, value) => sum + value, 0) / 1000
  const slow = frames.map((dt, index) => ({ dt, index })).filter((frame) => frame.dt > SLOW_FRAME_MS)
  console.log(
    `滚动    目标 ${SCROLL_PX_PER_SEC} px/s，实际滚了 ${scrolledPx} px 用 ${scrolledSec.toFixed(1)} s（${Math.round(scrolledPx / scrolledSec)} px/s）：帧间隔 ${stats(frames)}`,
  )
  console.log(
    `        超过 ${SLOW_FRAME_MS} ms 的帧 ${slow.length} 帧（${((slow.length / frames.length) * 100).toFixed(2)}%）；长任务 ${scrollPerf.longtasks.length} 条，最长 ${scrollPerf.longtasks.length === 0 ? 0 : Math.max(...scrollPerf.longtasks.map((task) => task.duration)).toFixed(0)} ms`,
  )
  for (const group of viewGroups()) {
    const groupFrames = frames.filter((_, index) => group.matches(viewports[index]!))
    if (groupFrames.length === 0) continue
    console.log(`        ${group.label}（${groupFrames.length} 帧）：${stats(groupFrames)}`)
  }
  const worst = [...slow].sort((a, b) => b.dt - a.dt).slice(0, 5)
  for (const frame of worst) {
    console.log(`        最卡：${frame.dt.toFixed(0)} ms @ ${viewports[frame.index]!.top} px，视口里 ${describeTypes(viewports[frame.index]!)}`)
  }
  if (scrollPerf.loafs.length > 0) console.log(`        滚动中的脚本归因：\n        ${topScripts(scrollPerf.loafs, 8)}`)
  console.log(`        滚动中新挂重块 ${mounts.length} 个：${describeMounts(mounts)}`)
  console.log(`截图    ${await w.shot(`perf-${kind}-bottom`)}`)

  // ─── 打字 ───
  const targetId = paragraphIds[Math.floor(paragraphIds.length / 2)]!
  try {
    await measureTyping(w, workspace, docId, targetId, blocks.length)
  } catch (error) {
    // 打字阶段出问题不该挡住后面两篇：记下来，接着量
    console.error(`打字    ✗ 没量成：${error instanceof Error ? error.message : String(error)}`)
  }
}

/** 在一段已有字的段落开头连上屏 10 次：量每一次的延迟，核对界面和落盘都是「上屏的字 + 原来的字」 */
async function measureTyping(w: Wem, workspace: string, docId: string, targetId: string, blockCount: number): Promise<void> {
  const page = w.page
  const original = (await getSnapshot(w, workspace, docId)).document.children.find((block) => block.id === targetId)?.content ?? ''
  await setCaret(page, targetId, 0)
  await installInputProbe(page)
  await installCaretProbe(page)
  await startFrameRecorder(page)
  // 打字这几秒的 CPU 采样：每一次上屏后主线程在忙什么
  const profiler = await page.createCDPSession()
  await profiler.send('Profiler.enable')
  await profiler.send('Profiler.setSamplingInterval', { interval: 500 })
  await profiler.send('Profiler.start')
  const commits: Array<{ text: string; sent: number; visibleMs: number }> = []
  let typedLength = 0
  for (let index = 0; index < COMMITS; index++) {
    const text = `【上屏 ${index + 1}】这一句由输入法一次上屏，后面紧跟着下一句。`
    typedLength += text.length
    const sent = Date.now()
    await w.commitText(text)
    await page.waitForFunction(
      (length) => (document.activeElement?.textContent ?? '').length >= length,
      { timeout: 10_000 },
      original.length + typedLength,
    )
    commits.push({ text, sent, visibleMs: Date.now() - sent })
    await sleep(COMMIT_GAP_MS)
  }
  const allFrames = await stopFrameRecorder(page)
  const { profile } = await profiler.send('Profiler.stop')
  await profiler.detach()
  const inputs = await takeInputProbe(page)
  assert.equal(inputs.length, COMMITS, '每一次上屏都该被探针记到')
  const fullText = commits.map((commit) => commit.text).join('')
  // 光标放在这一段的开头：上屏的字排在原来的字前面
  const expectedText = fullText + original

  const lastSent = commits.at(-1)!.sent
  let readMs = Number.NaN
  let snapshot = await getSnapshot(w, workspace, docId)
  let savedText = ''
  for (;;) {
    const readAt = performance.now()
    snapshot = await getSnapshot(w, workspace, docId)
    readMs = performance.now() - readAt
    savedText = snapshot.document.children.find((block) => block.id === targetId)?.content ?? ''
    if (savedText === expectedText) break
    if (Date.now() - lastSent > 20_000) {
      // 按上屏标记把存下来的正文切成序列，一眼看出哪一句重复了、错到哪了
      const marks = [...savedText.matchAll(/【上屏 (\d+)】/g)].map((match) => match[1])
      const firstSent = commits[0]!.sent
      const carets = (await takeCaretTrace(page))
        .map((sample) => `${sample.at - firstSent}:${sample.blockId === targetId ? '' : `${sample.blockId ?? '无'}@`}${sample.offset}`)
        .join(' ')
      const sends = commits.map((commit, index) => `${index + 1}@${commit.sent - firstSent}`).join(' ')
      throw new Error(
        `打完的字 20 秒内没有落盘。后端那一段 ${savedText.length} 字（应为 ${expectedText.length} 字），上屏标记的顺序：${marks.join(' → ')}（应为 1 → … → ${COMMITS}）；全文：${JSON.stringify(savedText)}；编辑器提示：${(await editorNotice(page)) ?? '无'}\n        各次上屏发出的时刻（毫秒）：${sends}\n        光标轨迹（时刻:偏移，第一句发出时为 0）：${carets}`,
      )
    }
    await sleep(50)
  }
  const savedMs = Date.now() - lastSent
  const domText = (await readDomTree(page)).find((block) => block.id === targetId)?.text
  assert.equal(domText, expectedText, '界面上那一段应是上屏的全文接原来的字')
  assert.equal(snapshot.document.children.length, blockCount, '打字不改块数')

  const visible = commits.map((commit) => commit.visibleMs)
  const handler = inputs.map((input) => (input.firstFrame ?? Number.NaN) - input.compositionEnd)
  const renderFrame = inputs.map((input) =>
    input.firstFrame === null || input.secondFrame === null ? Number.NaN : input.secondFrame - input.firstFrame,
  )
  const longestAfter = inputs.map((input) => longestFrame(allFrames, input.at, COMMIT_GAP_MS))
  console.log(`打字    ${COMMITS} 次上屏（每次间隔 ${COMMIT_GAP_MS} ms），共 ${fullText.length} 字，界面和落盘的正文都和送进去的一字不差`)
  console.log(`        发出 → 页面上看得见（CDP 往返）：${stats(visible)}`)
  console.log(`        compositionend → 下一帧开始（处理函数）：${stats(handler)}`)
  console.log(`        渲染那一帧的长度：${stats(renderFrame)}`)
  console.log(`        上屏后 ${COMMIT_GAP_MS} ms 内最长的一帧：${stats(longestAfter)}`)
  console.log(`        打字期间 CPU 自耗时 top（函数 @ 文件:行）：\n        ${topSelfTime(profile as CpuProfile, 10)}`)
  console.log(
    `        落盘：最后一次上屏后 ${savedMs} ms（含 300 ms 防抖和一次 blocks.update）；documents.get 读一遍这篇 ${readMs.toFixed(0)} ms`,
  )
}

// ─── 归并 ──────────────────────────────────────────────────────────

// 场景在模块顶层就开跑，表要写成函数：const 还在暂时性死区里
function viewGroups(): Array<{ label: string; matches(info: ViewportInfo): boolean }> {
  return [
    { label: '视口里有表格', matches: (info) => 'table' in info.types },
    { label: '视口里有代码块、没表格', matches: (info) => 'code_block' in info.types && !('table' in info.types) },
    { label: '视口里只有文字块', matches: (info) => !('code_block' in info.types) && !('table' in info.types) },
  ]
}

function describeTypes(info: ViewportInfo): string {
  return Object.entries(info.types)
    .map(([type, count]) => `${type}×${count}`)
    .join('，')
}

function describeMounts(mounts: HeavyMount[]): string {
  if (mounts.length === 0) return '（没有）'
  const byKind = new Map<string, number[]>()
  for (const mount of mounts) {
    const list = byKind.get(mount.kind) ?? []
    list.push(mount.ms)
    byKind.set(mount.kind, list)
  }
  return [...byKind.entries()]
    .map(([kind, values]) => `${kind} ${values.length} 个 ${stats(values)}`)
    .join('；')
}

// ─── 重块挂载探针 ──────────────────────────────────────────────────

/**
 * 在页面里盯 DOM 变化量单块挂载：占位/预览被换下（记时刻）→ 这一块的真组件元素（.cm-editor / .wem-tableblock）
 * 进 DOM（落时长）。代码块的真组件在 passive effect 里建，所以这段时间含 React 渲染、提交和 EditorView 构造；
 * 表格的组件元素在提交时就有，effect 里的强制布局由滚动帧本身量（帧间隔）。
 */
export async function installMountProbe(page: Page): Promise<void> {
  await page.evaluate(installMountProbeInPage)
}

export async function takeMounts(page: Page): Promise<HeavyMount[]> {
  return page.evaluate(() => {
    const taken = window.__wemMounts ?? []
    window.__wemMounts = []
    return taken
  })
}

function installMountProbeInPage(): void {
  window.__wemMountObserver?.disconnect()
  const starts = new Map<string, { at: number; kind: string }>()
  window.__wemMountStarts = starts
  window.__wemMounts = []
  const REAL = '.cm-editor, .wem-tableblock'
  const SLOT = '[data-heavy-placeholder], [data-heavy-preview]'
  const blockIdOf = (node: Node): string | null => {
    const el = node instanceof Element ? node : node.parentElement
    return el?.closest('[data-block-id]')?.getAttribute('data-block-id') ?? null
  }
  const kindOf = (slot: Element): string =>
    slot.getAttribute('data-heavy-placeholder') ?? slot.getAttribute('data-heavy-preview') ?? '?'
  window.__wemMountObserver = new MutationObserver((records) => {
    const now = performance.now()
    for (const record of records) {
      for (const node of record.removedNodes) {
        if (!(node instanceof Element)) continue
        const slot = node.matches(SLOT) ? node : node.querySelector(SLOT)
        if (slot === null) continue
        // 被换下来的节点已经脱离文档，closest 走不到块容器，块 id 只能从占位自己的属性读
        const id = slot.getAttribute('data-heavy-block')
        if (id !== null) starts.set(id, { at: now, kind: kindOf(slot) })
      }
      for (const node of record.addedNodes) {
        if (!(node instanceof Element)) continue
        if (!node.matches(REAL) && node.querySelector(REAL) === null) continue
        const id = blockIdOf(node)
        const start = id === null ? undefined : starts.get(id)
        if (id === null || start === undefined) continue
        starts.delete(id)
        // 取挂载那一刻的数组：takeMounts 换掉 window.__wemMounts 之后要把样本记到新数组里
        window.__wemMounts?.push({ id, kind: start.kind, ms: now - start.at })
      }
    }
  })
  window.__wemMountObserver.observe(document.body, { childList: true, subtree: true })
}
