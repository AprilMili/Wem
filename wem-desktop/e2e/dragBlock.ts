/**
 * 用块手柄把一块拖到另一块的前半/后半区：editor-drag.ts 和 editor-heavy.ts 共用。
 *
 * HTML5 拖放在 puppeteer 里走 CDP 的拖拽拦截：开 Input.setInterceptDrags 后，鼠标按住、移动真的触发
 * dragstart，拖拽数据被截下来交给测试，再用 dragOver / drop 在落点派发 dragover / drop。
 * 和手拖是同一条浏览器路径，只是数据由测试转交。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Wem } from './harness.ts'
import { readDomTree, signature, waitForSavedTree } from './editor.ts'

export interface DragOutcome {
  /** dragover 之后、drop 之前页面上的放置指示器有几条 */
  indicators: number
  /** 松手到 drop 事件处理完（含 CDP 往返） */
  domMs: number
}

interface Point {
  x: number
  y: number
}

/** 这一块的拖柄中心在页面上的位置（滚到中间再量） */
export async function handleCenterOf(page: Wem['page'], blockId: string): Promise<Point> {
  return page.evaluate(handleCenter, blockId)
}

export async function dragBlock(w: Wem, blockId: string, targetId: string, half: 'upper' | 'lower'): Promise<DragOutcome> {
  const page = w.page
  const start = await handleCenterOf(page, blockId)
  const target = await page.evaluate(dropPoint, targetId, half)
  const onScreen = await page.evaluate(
    (point) => point.x > 0 && point.x < window.innerWidth && point.y > 0 && point.y < window.innerHeight,
    target,
  )
  if (!onScreen) {
    throw new Error(`把 ${blockId} 的拖柄滚到中间之后落点 ${targetId} 不在屏幕上：拖拽的两块要在同一屏里`)
  }
  // 先把指针放到拖柄上停一下：拖柄平时不接事件，指针进了这一行才亮起来、才接事件
  await page.mouse.move(start.x, start.y)
  await sleep(250)
  await page.mouse.move(start.x, start.y)

  const data = await Promise.race([
    page.mouse.drag(start, target),
    sleep(5_000).then(() => {
      throw new Error(`按住 ${blockId} 的拖柄移动后浏览器没有开始拖拽（dragstart 没触发或被 preventDefault）`)
    }),
  ])
  await page.mouse.dragEnter(target, data)
  await page.mouse.dragOver(target, data)
  await sleep(80)
  const indicators = await page.evaluate(() => document.querySelectorAll('.wem-drop-indicator').length)
  const dropped = Date.now()
  await page.mouse.drop(target, data)
  await page.mouse.up()
  await sleep(60)
  return { indicators, domMs: Date.now() - dropped }
}

/** 等后端存成和界面一样的树，交回从调用起过了多少毫秒 */
export async function waitPersisted(w: Wem, workspace: string, docId: string, page: Wem['page']): Promise<number> {
  const started = Date.now()
  const expected = signature(await readDomTree(page))
  const snapshot = await waitForSavedTree(w, workspace, docId, expected, '拖放后的树')
  assert.deepEqual(signature(snapshot.document.children), expected, '后端存的树应和界面一模一样')
  return Date.now() - started
}

export async function dismissNotice(page: Wem['page']): Promise<void> {
  await page.evaluate(() => {
    const button = [...document.querySelectorAll<HTMLButtonElement>('.wem-editor-root [role="status"] button')].find(
      (b) => b.textContent?.trim() === '知道了',
    )
    button?.click()
  })
  await page.waitForFunction(() => document.querySelector('.wem-editor-root [role="status"]') === null)
}

// ─── 页面侧 ────────────────────────────────────────────────────────

/** 这一块自己的拖柄中心（子块的拖柄不算） */
function handleCenter(blockId: string): Point {
  const handle = document.querySelector<HTMLElement>(
    `[data-block-id="${blockId}"] > .wem-block-content .wem-drag-handle`,
  )
  if (handle === null) throw new Error(`页面上没有块 ${blockId} 的拖柄`)
  handle.scrollIntoView({ block: 'center', behavior: 'instant' })
  const rect = handle.getBoundingClientRect()
  return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
}

/** 落点：目标块的上四分之一（before）或下四分之一（after），横向上取块的中线 */
function dropPoint(blockId: string, half: 'upper' | 'lower'): Point {
  const block = document.querySelector<HTMLElement>(`[data-block-id="${blockId}"]`)
  if (block === null) throw new Error(`页面上没有块 ${blockId}`)
  const rect = block.getBoundingClientRect()
  return { x: rect.left + rect.width / 2, y: half === 'upper' ? rect.top + rect.height / 4 : rect.bottom - rect.height / 4 }
}