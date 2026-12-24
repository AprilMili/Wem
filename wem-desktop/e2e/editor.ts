/**
 * 编辑器 e2e 的公共步骤：node e2e/editor-*.ts 都从这里拿，各自只写自己的场景。
 *
 * 知识库工作空间跟着个人空间路径走（folderStore.personalDir → workspaceStore.init 打开它），所以
 * 场景开头把沙箱文件夹写进 localStorage 再重载页面，右侧知识库列表才列得出 RPC 建的文档。
 * 造文档一律走 RPC 直连 daemon（blocks.insert 一次一块，每块都重存整篇），不经过界面。
 *
 * 文件后半是跑在页面里的函数：puppeteer 把函数源码序列化后送进页面，引用不到模块里的东西，
 * 需要的值一律经参数传入，返回值必须能序列化。
 */
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import type { Wem } from './harness.ts'

/** 等界面、等落盘的上限；超过就是卡住了，带着现状报错 */
export const WAIT_MS = 30_000

// ─── 形状 ──────────────────────────────────────────────────────────

export interface Block {
  id: string
  type: string
  content?: string
  props?: Record<string, unknown>
  children?: Block[]
}

export interface Snapshot {
  document: { id: string; title: string; children: Block[] }
  version: string
}

/** 界面上读出来的一块：自己那一行的文字（代码块读 CM 各行，表格读各格的值），连子块 */
export interface DomBlock {
  id: string
  type: string
  text: string
  children: DomBlock[]
}

// ─── 造数据 ────────────────────────────────────────────────────────

/**
 * 打开沙箱文件夹成工作空间。workspaces.init 幂等：已经初始化过的文件夹直接打开，
 * 没初始化过的先建 .wem——workspaces.open 只读，碰上裸文件夹回 -32004。
 */
export async function openSandboxWorkspace(w: Wem): Promise<string> {
  const { workspace } = await w.rpc<{ workspace: { id: string } }>('workspaces.init', { path: w.workspaceDir })
  return workspace.id
}

/** 打开沙箱文件夹成工作空间，建一篇空文档 */
export async function createDocument(w: Wem, title: string): Promise<{ workspace: string; docId: string }> {
  const workspace = await openSandboxWorkspace(w)
  const { document } = await w.rpc<Snapshot>('documents.create', { workspace, title })
  return { workspace, docId: document.id }
}

/** 按顺序把块追加到文档末尾。每次 RPC 都重存整篇，几千块要几十秒，进度打出来 */
export async function appendBlocks(w: Wem, workspace: string, docId: string, blocks: Block[]): Promise<void> {
  const started = performance.now()
  for (let index = 0; index < blocks.length; index++) {
    await w.rpc('blocks.insert', { workspace, doc_id: docId, block: blocks[index] })
    if ((index + 1) % 500 === 0) {
      const ms = Math.round(performance.now() - started)
      console.log(`      造文档 ${index + 1}/${blocks.length} 个顶层块，${ms} ms`)
    }
  }
}

/** blocks.insert_many 一批最多几个顶层块：一批只重存一次整篇，上千块在一秒上下 */
const INSERT_MANY_BATCH = 400

/**
 * 按顺序把一整批块追加到文档末尾，走 blocks.insert_many（一批 400 个顶层块，子块跟着父块一次进去）。
 * 造几千块的文档从几十秒降到一秒上下；只是造数据用，整批是同一位置、按数组顺序紧排在末尾。
 */
export async function appendBlocksMany(w: Wem, workspace: string, docId: string, blocks: Block[]): Promise<void> {
  const started = performance.now()
  for (let index = 0; index < blocks.length; index += INSERT_MANY_BATCH) {
    await w.rpc('blocks.insert_many', {
      workspace,
      doc_id: docId,
      blocks: blocks.slice(index, index + INSERT_MANY_BATCH),
    })
  }
  console.log(
    `      造文档 ${countBlocks(blocks)} 块（顶层 ${blocks.length}），${Math.ceil(blocks.length / INSERT_MANY_BATCH)} 次 blocks.insert_many 共 ${Math.round(performance.now() - started)} ms`,
  )
}

export function getSnapshot(w: Wem, workspace: string, docId: string): Promise<Snapshot> {
  return w.rpc<Snapshot>('documents.get', { workspace, doc_id: docId })
}

export function countBlocks(blocks: Block[]): number {
  return blocks.reduce((sum, block) => sum + 1 + countBlocks(block.children ?? []), 0)
}

/** 轮询 documents.get 直到后端存成的树满足 done；超时带着现在存的是什么报错 */
export async function waitSaved(
  w: Wem,
  workspace: string,
  docId: string,
  done: (snapshot: Snapshot) => boolean,
  what: string,
): Promise<Snapshot> {
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const snapshot = await getSnapshot(w, workspace, docId)
    if (done(snapshot)) return snapshot
    if (Date.now() > deadline) {
      throw new Error(`后端 ${WAIT_MS} ms 内没有存成「${what}」，现在存的是：\n${signature(snapshot.document.children).join('\n')}`)
    }
    await sleep(100)
  }
}

// ─── 界面 ──────────────────────────────────────────────────────────

/** 把沙箱文件夹设成个人空间并重载页面：知识库工作空间跟着这条路径走，App 启动时按它打开 */
export async function adoptPersonalSpace(w: Wem): Promise<void> {
  await w.page.evaluate(setPersonalDir, w.workspaceDir)
  await reloadPage(w.page)
}

export async function reloadPage(page: Page): Promise<void> {
  await page.reload({ waitUntil: 'load' })
  await page.waitForFunction(firstScreenRendered, { timeout: WAIT_MS })
  await page.evaluate(() => document.fonts.ready)
}

/**
 * 在右侧知识库列表里点开这篇文档，等编辑器把 expectBlocks 个块（连子块）都画出来。
 * 交回从点击到画完的毫秒数（页面里的 performance.now）。量的是 openDocument 的 RPC 加首屏渲染。
 */
export async function openDocInUi(page: Page, title: string, expectBlocks: number): Promise<number> {
  // 后台页的 requestAnimationFrame 是停着的，靠 rAF 轮询的等待永远等不到：先把这一页拉到前台
  await page.bringToFront()
  // 文档树的行是 role=treeitem 的 div，名字在 aria-label 上
  await page.waitForFunction(
    (title) =>
      [...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].some(
        (row) => row.getAttribute('aria-label') === title && row.getBoundingClientRect().width > 0,
      ),
    { timeout: WAIT_MS },
    title,
  )
  await page.evaluate(ensureKnowledgeListOpen)
  await page.evaluate((title) => {
    window.__wemOpenAt = performance.now()
    const row = [...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].find(
      (item) => item.getAttribute('aria-label') === title && item.getBoundingClientRect().width > 0,
    )
    if (row === undefined) throw new Error(`知识库列表里没有「${title}」`)
    row.click()
  }, title)
  try {
    await page.waitForFunction(editorReady, { timeout: WAIT_MS }, title, expectBlocks)
  } catch (error) {
    // 超时的话把页面现状带上：几个编辑器、是不是还在加载、画了几块，省得对着一个 TimeoutError 猜
    const state = await page.evaluate(() => ({
      editors: document.querySelectorAll('.wem-editor-root').length,
      loading: document.querySelectorAll('.wem-editor-loading').length,
      titles: [...document.querySelectorAll('.wem-editor-title')].map((input) => (input as HTMLInputElement).value),
      blocks: document.querySelectorAll('.wem-block-tree [data-block-id]').length,
      tabs: [...document.querySelectorAll('[role="tab"]')].map((tab) => tab.textContent?.trim()),
      notice: document.querySelector('.wem-editor-root [role="status"]')?.textContent ?? null,
    }))
    throw new Error(`打开「${title}」后 ${WAIT_MS} ms 内编辑器没就绪，页面现状：${JSON.stringify(state)}`, { cause: error })
  }
  return page.evaluate(() => performance.now() - (window.__wemOpenAt ?? 0))
}

export async function setCaret(page: Page, blockId: string, offset: number): Promise<void> {
  await page.evaluate(placeCaret, blockId, offset)
}

export async function undo(page: Page): Promise<void> {
  await page.keyboard.down('Control')
  await page.keyboard.press('z')
  await page.keyboard.up('Control')
}

export async function redo(page: Page): Promise<void> {
  await page.keyboard.down('Control')
  await page.keyboard.press('y')
  await page.keyboard.up('Control')
}

/** 编辑器顶上的那条提示（「这一步没法回退」「没有保存成功」之类）；没有就 null */
export async function editorNotice(page: Page): Promise<string | null> {
  return page.evaluate(() => document.querySelector('.wem-editor-root [role="status"]')?.textContent ?? null)
}

// ─── 比对 ──────────────────────────────────────────────────────────

/**
 * 一棵树写成一行一块：缩进表示层级，后面是类型、id、文字。界面读的和后端存的都是这个形状。
 * withIds 为 false 时不写 id：粘贴出来的块的 id 是前端随机生成的，事先写不进期望里。
 */
export function signature(blocks: Array<Block | DomBlock>, options: { withIds?: boolean } = {}): string[] {
  return lines(blocks, 0, options.withIds ?? true)
}

function lines(blocks: Array<Block | DomBlock>, depth: number, withIds: boolean): string[] {
  const out: string[] = []
  for (const block of blocks) {
    const text = 'text' in block ? block.text : (block.content ?? '')
    const id = withIds ? ` ${block.id}` : ''
    out.push(`${'  '.repeat(depth)}${block.type}${id} ${JSON.stringify(text)}`)
    out.push(...lines(block.children ?? [], depth + 1, withIds))
  }
  return out
}

export function sameSignature(actual: string[], expected: string[]): boolean {
  return actual.length === expected.length && actual.every((line, index) => line === expected[index])
}

export function describeDifference(actual: string[], expected: string[]): string {
  return `期望：\n${expected.join('\n')}\n实际：\n${actual.join('\n')}`
}

/** 轮询界面上的树，直到和 expected 一模一样；超时带着两边的样子报错。withIds 跟生成 expected 时一致 */
export async function waitForDom(
  page: Page,
  expected: string[],
  what: string,
  options: { withIds?: boolean } = {},
): Promise<void> {
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const actual = signature(await readDomTree(page), options)
    if (sameSignature(actual, expected)) return
    if (Date.now() > deadline) {
      throw new Error(`界面 ${WAIT_MS} ms 内没有变成「${what}」。\n${describeDifference(actual, expected)}`)
    }
    await sleep(50)
  }
}

export async function waitForSavedTree(
  w: Wem,
  workspace: string,
  docId: string,
  expected: string[],
  what: string,
  options: { withIds?: boolean } = {},
): Promise<Snapshot> {
  return waitSaved(
    w,
    workspace,
    docId,
    (snapshot) => sameSignature(signature(snapshot.document.children, options), expected),
    what,
  )
}

// ─── 性能采样 ──────────────────────────────────────────────────────

export interface LoafScript {
  duration: number
  invoker?: string
  url?: string
  fn?: string
}

export interface Loaf {
  at: number
  duration: number
  blocking: number
  scripts: LoafScript[]
}

export interface Perf {
  longtasks: { at: number; duration: number }[]
  loafs: Loaf[]
}

export interface Frame {
  /** Date.now()，和 Node 侧对得上 */
  at: number
  /** 距上一帧的毫秒数 */
  dt: number
}

interface FrameRecorder {
  frames: Frame[]
  stop: boolean
}

/** 一次输入法上屏：compositionend 的时刻，和它之后第一帧、第二帧开始的时刻（页面里的 performance.now） */
export interface InputSample {
  /** Date.now()，和帧记录对得上 */
  at: number
  compositionEnd: number
  firstFrame: number | null
  secondFrame: number | null
}

/** 一次选区变化：什么时候、在哪一块、光标在第几个字上 */
export interface CaretSample {
  at: number
  blockId: string | null
  offset: number
}

declare global {
  interface Window {
    __wemPerf?: { longtasks: { at: number; duration: number }[]; loafs: Loaf[] }
    __wemFrames?: FrameRecorder
    __wemOpenAt?: number
    __wemInputs?: InputSample[]
    __wemCarets?: CaretSample[]
  }
}

/** longtask（≥50 ms 的主线程任务）和 long-animation-frame（≥50 ms 的帧，带脚本归因）都记下来 */
export async function installPerfObservers(page: Page): Promise<void> {
  await page.evaluate(installObservers)
}

export async function takePerf(page: Page): Promise<Perf> {
  return page.evaluate(() => {
    const store = window.__wemPerf
    const taken: Perf = { longtasks: store?.longtasks ?? [], loafs: store?.loafs ?? [] }
    if (store !== undefined) {
      store.longtasks = []
      store.loafs = []
    }
    return taken
  })
}

/** 每帧记一笔，用来量打字、拖拽之后那一帧有多长 */
export async function startFrameRecorder(page: Page): Promise<void> {
  await page.evaluate(() => {
    const recorder: FrameRecorder = { frames: [], stop: false }
    window.__wemFrames = recorder
    let last = performance.now()
    const tick = (): void => {
      const now = performance.now()
      recorder.frames.push({ at: Date.now(), dt: now - last })
      last = now
      if (!recorder.stop) requestAnimationFrame(tick)
    }
    requestAnimationFrame(tick)
  })
}

export async function stopFrameRecorder(page: Page): Promise<Frame[]> {
  return page.evaluate(() => {
    const recorder = window.__wemFrames
    if (recorder === undefined) return []
    recorder.stop = true
    return recorder.frames
  })
}

/**
 * 在 document 上捕获 compositionend：记下它的时刻，和它之后第一帧、第二帧开始的时刻。
 * 捕获阶段跑在 React 的处理函数前面，所以第一帧的回调也排在编辑器排的那一帧渲染之前：
 * firstFrame − compositionEnd 是处理函数本身的耗时，secondFrame − firstFrame 是渲染那一帧的长度。
 */
export async function installInputProbe(page: Page): Promise<void> {
  await page.evaluate(() => {
    if (window.__wemInputs !== undefined) return
    window.__wemInputs = []
    document.addEventListener(
      'compositionend',
      () => {
        const sample: InputSample = {
          at: Date.now(),
          compositionEnd: performance.now(),
          firstFrame: null,
          secondFrame: null,
        }
        window.__wemInputs?.push(sample)
        requestAnimationFrame(() => {
          sample.firstFrame = performance.now()
          requestAnimationFrame(() => {
            sample.secondFrame = performance.now()
          })
        })
      },
      true,
    )
  })
}

export async function takeInputProbe(page: Page): Promise<InputSample[]> {
  return page.evaluate(() => {
    const taken = window.__wemInputs ?? []
    window.__wemInputs = []
    return taken
  })
}

/** 记下每一次选区变化：打字打乱了的时候，看光标是不是被谁挪回去了 */
export async function installCaretProbe(page: Page): Promise<void> {
  await page.evaluate(() => {
    if (window.__wemCarets !== undefined) return
    window.__wemCarets = []
    document.addEventListener('selectionchange', () => {
      const active = document.activeElement as HTMLElement | null
      if (active === null || !active.isContentEditable) {
        window.__wemCarets?.push({ at: Date.now(), blockId: null, offset: -1 })
        return
      }
      const selection = window.getSelection()
      if (selection === null || selection.rangeCount === 0) return
      const range = selection.getRangeAt(0)
      const before = range.cloneRange()
      before.selectNodeContents(active)
      before.setEnd(range.startContainer, range.startOffset)
      window.__wemCarets?.push({
        at: Date.now(),
        blockId: active.closest('[data-block-id]')?.getAttribute('data-block-id') ?? null,
        offset: before.toString().length,
      })
    })
  })
}

export async function takeCaretTrace(page: Page): Promise<CaretSample[]> {
  return page.evaluate(() => {
    const taken = window.__wemCarets ?? []
    window.__wemCarets = []
    return taken
  })
}

export interface ScrollChunk {
  frames: number[]
  /** 每一帧时的 scrollTop，用来事后查那一帧视口里是哪些块 */
  tops: number[]
  atEnd: boolean
}

/** 以 pxPerFrame 的速度往下滚最多 distance 像素；每帧记 rAF 间隔 */
export async function scrollChunk(page: Page, distance: number, pxPerFrame: number): Promise<ScrollChunk> {
  return page.evaluate(scrollBy, distance, pxPerFrame)
}

export interface ViewportInfo {
  top: number
  /** 视口里看得见的顶层块的类型 */
  topTypes: string[]
  /** 视口里看得见的所有块（连子块）按类型数 */
  types: Record<string, number>
}

/** 滚完之后按每个 scrollTop 算当时视口里看得见哪些块 */
export async function attributeTops(page: Page, tops: number[]): Promise<ViewportInfo[]> {
  return page.evaluate(describeViewports, tops)
}

export interface HeapInfo {
  heapMb: number | null
  elements: number
  codeEditors: number
  scrollHeight: number
  blocks: number
}

export async function heapAndDom(page: Page): Promise<HeapInfo> {
  return page.evaluate(() => {
    const memory = (performance as Performance & { memory?: { usedJSHeapSize: number } }).memory
    let scroller = document.querySelector<HTMLElement>('.wem-editor-root')
    while (scroller !== null) {
      const overflow = getComputedStyle(scroller).overflowY
      if ((overflow === 'auto' || overflow === 'scroll') && scroller.scrollHeight > scroller.clientHeight + 1) break
      scroller = scroller.parentElement
    }
    const scrolled = scroller ?? (document.scrollingElement as HTMLElement)
    return {
      heapMb: memory === undefined ? null : Math.round(memory.usedJSHeapSize / 1048576),
      elements: document.getElementsByTagName('*').length,
      codeEditors: document.querySelectorAll('.cm-editor').length,
      scrollHeight: scrolled.scrollHeight,
      blocks: document.querySelectorAll('.wem-block-tree [data-block-id]').length,
    }
  })
}

export function percentile(values: number[], percent: number): number {
  if (values.length === 0) return Number.NaN
  const sorted = [...values].sort((a, b) => a - b)
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil((percent / 100) * sorted.length) - 1))
  return sorted[index]
}

/** avg / p50 / p95 / p99 / max 一行 */
export function stats(values: number[]): string {
  if (values.length === 0) return '（没有样本）'
  const avg = values.reduce((sum, value) => sum + value, 0) / values.length
  const fmt = (value: number): string => value.toFixed(1)
  return `avg ${fmt(avg)} / p50 ${fmt(percentile(values, 50))} / p95 ${fmt(percentile(values, 95))} / p99 ${fmt(percentile(values, 99))} / max ${fmt(Math.max(...values))} ms（n=${values.length}）`
}

/** 脚本归因按「函数 @ 文件」合并，按时长排 */
export function topScripts(loafs: Loaf[], limit: number): string {
  const byScript = new Map<string, { total: number; count: number }>()
  for (const loaf of loafs) {
    for (const script of loaf.scripts) {
      const file = script.url === undefined ? '(内联)' : script.url.replace(/^https?:\/\/[^/]+/, '')
      const key = `${script.fn ?? '(匿名)'} @ ${file}`
      const entry = byScript.get(key) ?? { total: 0, count: 0 }
      entry.total += script.duration
      entry.count += 1
      byScript.set(key, entry)
    }
  }
  return [...byScript.entries()]
    .sort((a, b) => b[1].total - a[1].total)
    .slice(0, limit)
    .map(([key, entry]) => `${key}：${entry.total.toFixed(0)} ms / ${entry.count} 次`)
    .join('\n        ')
}

/** 从 at 起 windowMs 内最长的一帧；窗口里一帧都没有是 NaN */
export function longestFrame(frames: Frame[], at: number, windowMs: number): number {
  const within = frames.filter((frame) => frame.at >= at && frame.at <= at + windowMs).map((frame) => frame.dt)
  return within.length === 0 ? Number.NaN : Math.max(...within)
}

/** CDP 采到的 CPU profile（Profiler.start / stop 交回的形状） */
export interface CpuProfile {
  nodes: Array<{ id: number; callFrame: { functionName: string; url: string; lineNumber: number } }>
  samples?: number[]
  timeDeltas?: number[]
}

/** CPU 采样里每个函数的自耗时（采样落在它身上的时间），按时长排；前 limit 条 */
export function topSelfTime(profile: CpuProfile, limit: number): string {
  const frames = new Map(profile.nodes.map((node) => [node.id, node.callFrame]))
  const self = new Map<number, number>()
  const samples = profile.samples ?? []
  const deltas = profile.timeDeltas ?? []
  samples.forEach((id, index) => {
    self.set(id, (self.get(id) ?? 0) + (deltas[index] ?? 0))
  })
  const fileOf = (url: string): string => url.replace(/^https?:\/\/[^/]+/, '').replace(/^\/@fs\/[^/]+\/[^/]+\/[^/]+/, '')
  return [...self.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, limit)
    .map(([id, micros]) => {
      const frame = frames.get(id)
      return `${frame?.functionName || '(匿名)'} @ ${frame === undefined ? '(?)' : `${fileOf(frame.url)}:${frame.lineNumber + 1}`}：${(micros / 1000).toFixed(0)} ms`
    })
    .join('\n        ')
}

// ─── 页面侧 ────────────────────────────────────────────────────────

function setPersonalDir(dir: string): void {
  localStorage.setItem(
    'wem-folders',
    JSON.stringify({ state: { personalDir: dir, dir: null, recent: [] }, version: 0 }),
  )
}

function firstScreenRendered(): boolean {
  const root = document.getElementById('root')
  return root !== null && root.childElementCount > 0
}

/** 右侧知识库列表收着就拉开（活动栏上那个按钮点一下是拉开、再点是收起，所以先看它开着没有） */
function ensureKnowledgeListOpen(): void {
  const collapse = document.querySelector<HTMLButtonElement>('button[title="收起右侧边栏"]')
  const panel = collapse?.parentElement?.parentElement
  if (panel !== undefined && panel !== null && panel.getBoundingClientRect().width >= 10) return
  document.querySelector<HTMLButtonElement>('button[title^="知识库"]')?.click()
}

function editorReady(title: string, expectBlocks: number): boolean {
  const root = document.querySelector('.wem-editor-root')
  if (root === null || root.classList.contains('wem-editor-loading')) return false
  const input = document.querySelector('.wem-editor-title') as HTMLInputElement | null
  if (input?.value !== title) return false
  return document.querySelectorAll('.wem-block-tree [data-block-id]').length === expectBlocks
}

export async function readDomTree(page: Page): Promise<DomBlock[]> {
  return page.evaluate(() => {
    // contentEditable 里的文字：文本节点照抄，<br> 算一个换行（软换行贴进来时浏览器会插 br）；
    // 末尾那个 br 是浏览器给空行垫底用的，不算
    const editableText = (el: HTMLElement): string => {
      let out = ''
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT)
      for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
        if (node.nodeType === Node.TEXT_NODE) out += node.textContent ?? ''
        else if (node.nodeName === 'BR') out += '\n'
      }
      return out.replace(/\n$/, '')
    }
    const read = (el: Element): DomBlock => {
      const type = el.getAttribute('data-block-type') ?? ''
      const content = el.querySelector(':scope > .wem-block-content')
      let text = ''
      if (content !== null && type === 'table') {
        text = Array.from(content.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('.wem-tableblock-cell-input'))
          .map((cell) => cell.value)
          .join(' | ')
      } else if (content !== null && type !== 'list') {
        const lines = content.querySelectorAll('.cm-line')
        const editable = content.querySelector<HTMLElement>('[contenteditable="true"]')
        text =
          lines.length > 0
            ? Array.from(lines).map((line) => line.textContent ?? '').join('\n')
            : (editable === null ? '' : editableText(editable))
      }
      return {
        id: el.getAttribute('data-block-id') ?? '',
        type,
        text,
        children: Array.from(
          el.querySelectorAll(':scope > .wem-block-children-wrapper > .wem-block-children > .wem-block-container'),
          read,
        ),
      }
    }
    return Array.from(document.querySelectorAll('.wem-block-tree > .wem-block-container'), read)
  })
}

/** 把光标放进一块的第 offset 个字上：先聚焦，再按文字节点找位置，找不到就落到末尾 */
function placeCaret(blockId: string, offset: number): void {
  const el = document.querySelector<HTMLElement>(`[data-block-id="${blockId}"] > .wem-block-content [contenteditable="true"]`)
  if (el === null) throw new Error(`页面上没有块 ${blockId} 的可编辑元素`)
  el.scrollIntoView({ block: 'center', behavior: 'instant' })
  el.focus()
  const selection = window.getSelection()
  if (selection === null) throw new Error('拿不到 selection')
  const range = document.createRange()
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT)
  let current = 0
  let placed = false
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    const length = node.textContent?.length ?? 0
    if (current + length >= offset) {
      range.setStart(node, offset - current)
      placed = true
      break
    }
    current += length
  }
  if (!placed) {
    range.selectNodeContents(el)
    range.collapse(false)
  }
  selection.removeAllRanges()
  selection.addRange(range)
}

function installObservers(): void {
  if (window.__wemPerf !== undefined) return
  const store = { longtasks: [] as { at: number; duration: number }[], loafs: [] as Loaf[] }
  window.__wemPerf = store
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries()) store.longtasks.push({ at: entry.startTime, duration: entry.duration })
  }).observe({ type: 'longtask' })
  try {
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) {
        const loaf = entry as PerformanceEntry & {
          blockingDuration?: number
          scripts?: Array<{
            duration?: number
            invoker?: string
            sourceURL?: string
            sourceFunctionName?: string
          }>
        }
        store.loafs.push({
          at: entry.startTime,
          duration: entry.duration,
          blocking: loaf.blockingDuration ?? 0,
          scripts: (loaf.scripts ?? []).map((script) => ({
            duration: script.duration ?? 0,
            invoker: script.invoker,
            url: script.sourceURL,
            fn: script.sourceFunctionName,
          })),
        })
      }
    }).observe({ type: 'long-animation-frame' })
  } catch {
    // 这个浏览器不认 long-animation-frame：只剩 longtask 的时长，没有脚本归因
  }
}

async function scrollBy(distance: number, pxPerFrame: number): Promise<ScrollChunk> {
  let el = document.querySelector<HTMLElement>('.wem-editor-root')
  while (el !== null) {
    const overflow = getComputedStyle(el).overflowY
    if ((overflow === 'auto' || overflow === 'scroll') && el.scrollHeight > el.clientHeight + 1) break
    el = el.parentElement
  }
  el ??= document.scrollingElement as HTMLElement
  const frames: number[] = []
  const tops: number[] = []
  const end = el.scrollTop + distance
  let last = performance.now()
  await new Promise<void>((resolve) => {
    const tick = (now: number): void => {
      frames.push(now - last)
      tops.push(el.scrollTop)
      last = now
      if (el.scrollTop + el.clientHeight >= el.scrollHeight - 1 || el.scrollTop >= end) {
        resolve()
        return
      }
      el.scrollTop = Math.min(el.scrollTop + pxPerFrame, end)
      requestAnimationFrame(tick)
    }
    requestAnimationFrame(tick)
  })
  return { frames, tops, atEnd: el.scrollTop + el.clientHeight >= el.scrollHeight - 1 }
}

function describeViewports(tops: number[]): ViewportInfo[] {
  let el = document.querySelector<HTMLElement>('.wem-editor-root')
  while (el !== null) {
    const overflow = getComputedStyle(el).overflowY
    if ((overflow === 'auto' || overflow === 'scroll') && el.scrollHeight > el.clientHeight + 1) break
    el = el.parentElement
  }
  el ??= document.scrollingElement as HTMLElement
  const base = el.scrollTop
  const viewport = el.clientHeight
  const measure = (selector: string) =>
    Array.from(el.querySelectorAll<HTMLElement>(selector)).map((node) => {
      const rect = node.getBoundingClientRect()
      return { top: rect.top + base, bottom: rect.bottom + base, type: node.getAttribute('data-block-type') ?? '?' }
    })
  const all = measure('.wem-block-container')
  const top = measure('.wem-block-tree > .wem-block-container')
  return tops.map((scrollTop) => {
    const edge = scrollTop + viewport
    const visible = (list: Array<{ top: number; bottom: number; type: string }>) =>
      list.filter((block) => block.top < edge && block.bottom > scrollTop)
    const types: Record<string, number> = {}
    for (const block of visible(all)) types[block.type] = (types[block.type] ?? 0) + 1
    return { top: scrollTop, topTypes: visible(top).map((block) => block.type), types }
  })
}
