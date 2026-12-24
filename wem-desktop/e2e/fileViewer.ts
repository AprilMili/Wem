/**
 * 文件查看器场景：node e2e/fileViewer.ts
 *
 * 把 e2e/fixtures 里的 sample.png（48×32）与 sample.pdf（2 页，第 2 页是预定义 CMap 的中文）
 * 放进沙箱工作台，从文件树点开：
 * - 图片：<img> 的字节走 daemon 的 GET /file?path=（浏览器模式经 vite 代理），natural 尺寸对，
 *   放大 / 旋转 90° / 原始大小按钮改变变换与百分比读数；
 * - PDF：pdfjs-dist 把页面画在 canvas 上（有深色像素、白纸底），页码输入 / 下一页 / 总页数可用，
 *   缩放（放大、原始大小 100%、适合宽度 / 适合页）生效，旋转改变画布长宽，文本层可选中拿到正文，
 *   缩略图侧栏列出两页；第 2 页的中文说明 CMap 随包资源取到了。
 *
 * 纯浏览器跑（不经 Electron）：daemon 端口由 harness 挑，vite 代理由 electron.vite.config.ts 给。
 */
import assert from 'node:assert/strict'
import { copyFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

const E2E_DIR = path.dirname(fileURLToPath(import.meta.url))
const FIXTURES = path.join(E2E_DIR, 'fixtures')
const PNG = { name: 'sample.png', width: 48, height: 32 }
const PDF = { name: 'sample.pdf', pages: 2 }

const t0 = performance.now()

/** 文件树里按绝对路径点一行（行是 role=treeitem 的 div，自己可点） */
async function clickTreeFile(page: Page, filePath: string): Promise<void> {
  const target = filePath.replace(/\\/g, '/').toLowerCase()
  await page.waitForFunction(
    (want) =>
      [...document.querySelectorAll<HTMLElement>('[data-section="file-tree"] [data-tree-path]')].some(
        (row) => (row.dataset['treePath'] ?? '').replace(/\\/g, '/').toLowerCase() === want,
      ),
    { timeout: WAIT_MS, polling: 200 },
    target,
  )
  await page.evaluate((want) => {
    const rows = [...document.querySelectorAll<HTMLElement>('[data-section="file-tree"] [data-tree-path]')]
    const row = rows.find((item) => (item.dataset['treePath'] ?? '').replace(/\\/g, '/').toLowerCase() === want)
    if (row === undefined) throw new Error(`文件树里没有 ${want}`)
    row.click()
  }, target)
}

/** 点一个带文字标签的图标钮（按 aria-label 找、要可见） */
async function clickIconButton(page: Page, label: string): Promise<void> {
  await page.evaluate((name) => {
    const hit = [...document.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) => button.getAttribute('aria-label') === name && button.getClientRects().length > 0,
    )
    if (hit === undefined) throw new Error(`找不到按钮「${name}」`)
    hit.click()
  }, label)
}

/** PDF 工具栏「更多」里的文字菜单项 */
async function clickPdfMore(page: Page, label: string): Promise<void> {
  await clickIconButton(page, '更多')
  await page.waitForFunction(
    (needle) =>
      [...document.querySelectorAll<HTMLButtonElement>('[data-slot="popover-content"] button')].some((button) =>
        (button.textContent ?? '').includes(needle),
      ),
    { timeout: WAIT_MS },
    label,
  )
  await page.evaluate((needle) => {
    const hit = [...document.querySelectorAll<HTMLButtonElement>('[data-slot="popover-content"] button')].find(
      (button) => (button.textContent ?? '').includes(needle),
    )
    if (hit === undefined) throw new Error(`更多菜单里没有「${needle}」`)
    hit.click()
  }, label)
}

/** PDF 工具栏上的缩放百分比读数 */
async function zoomReading(page: Page): Promise<string> {
  return page.evaluate(() => {
    const label = [...document.querySelectorAll<HTMLElement>('.wem-pdf .tabular-nums')]
      .map((element) => (element.textContent ?? '').trim())
      .find((text) => text.endsWith('%'))
    return label ?? ''
  })
}

/** 当前页 canvas（.wem-pdf-page 里那张，不是缩略图）上比白纸暗的已画像素数 */
async function canvasInk(page: Page): Promise<{ width: number; height: number; ink: number }> {
  return page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>('.wem-pdf-page canvas')
    if (canvas === null || canvas.width === 0) return { width: 0, height: 0, ink: 0 }
    const context = canvas.getContext('2d')
    if (context === null) return { width: canvas.width, height: canvas.height, ink: 0 }
    const data = context.getImageData(0, 0, canvas.width, canvas.height).data
    let ink = 0
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 0 && data[i] + data[i + 1] + data[i + 2] < 240) ink++
    }
    return { width: canvas.clientWidth, height: canvas.clientHeight, ink }
  })
}

await withWem(async (w) => {
  const workbench = w.workspaceDir
  await copyFile(path.join(FIXTURES, PNG.name), path.join(workbench, PNG.name))
  await copyFile(path.join(FIXTURES, PDF.name), path.join(workbench, PDF.name))
  await w.page.evaluate(
    (value) => localStorage.setItem('wem-folders', JSON.stringify({ state: value, version: 0 })),
    { personalDir: w.dataDir, dir: workbench, recent: [workbench] },
  )
  await reloadPage(w.page)

  // 活动栏点「工作台」→ 左侧栏切到文件视图，等文件树列出样本
  await w.page.evaluate(() => {
    const hit = [...document.querySelectorAll<HTMLElement>('button')].find(
      (button) => button.getAttribute('title') === '工作台' && button.getClientRects().length > 0,
    )
    if (hit === undefined) throw new Error('活动栏上没有「工作台」')
    // 点当前项是折叠：只在它不是当前项时点
    if (hit.getAttribute('aria-current') !== 'page') hit.click()
  })
  await w.page.waitForFunction(
    (name) =>
      [...document.querySelectorAll<HTMLElement>('[data-section="file-tree"] [data-tree-path]')].some((row) =>
        (row.dataset['treePath'] ?? '').toLowerCase().endsWith(name),
      ),
    { timeout: WAIT_MS, polling: 200 },
    PNG.name,
  )
  console.log(`[fileViewer] 文件树  列出 ${PNG.name} 与 ${PDF.name}（工作台 ${workbench}）`)

  // ─── 一、图片查看器 ────────────────────────────────────────────
  await clickTreeFile(w.page, path.join(workbench, PNG.name))
  await w.page.waitForFunction(
    ([alt, width, height]) => {
      const img = document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)
      return img !== null && img.complete && img.naturalWidth === width && img.naturalHeight === height
    },
    { timeout: WAIT_MS, polling: 200 },
    [PNG.name, PNG.width, PNG.height],
  )
  // img 解码完成的那一刻 React 还没把 natural 尺寸渲进头部：等头部真的显示尺寸再读
  await w.page.waitForFunction(
    ([alt, text]) =>
      (document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)?.parentElement?.parentElement?.querySelector('span.truncate')
        ?.textContent ?? '').includes(text),
    { timeout: WAIT_MS, polling: 200 },
    [PNG.name, `${PNG.width} × ${PNG.height}`],
  )
  const imageState = await w.page.evaluate((alt) => {
    const img = document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)
    if (img === null) throw new Error('图片查看器里没有 img')
    const header = img.parentElement?.parentElement?.querySelector('span.truncate')?.textContent ?? ''
    return { src: img.currentSrc || img.src, header, transform: img.style.transform }
  }, PNG.name)
  assert.ok(imageState.src.includes('/file?path='), `图片字节走 /file?path=：${imageState.src}`)
  assert.ok(imageState.header.includes(`${PNG.width} × ${PNG.height}`), `头部显示 natural 尺寸：${imageState.header}`)
  console.log(`[fileViewer] 图片  48×32 可见，src=${imageState.src.replace(/^https?:\/\/[^/]+/, '')}，头部「${imageState.header}」`)

  await clickIconButton(w.page, '放大')
  await w.page.waitForFunction(
    ([alt, previous]) => {
      const img = document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)
      return img !== null && img.style.transform !== previous
    },
    { timeout: WAIT_MS },
    [PNG.name, imageState.transform],
  )
  const zoomedPercent = await w.page.evaluate((alt) => {
    const img = document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)
    return img?.parentElement?.parentElement?.querySelector('span.truncate')?.textContent ?? ''
  }, PNG.name)
  assert.ok(zoomedPercent.includes('125%'), `放大一格到 125%：${zoomedPercent}`)

  await clickIconButton(w.page, '旋转 90°')
  await w.page.waitForFunction(
    (alt) => document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)?.style.transform.includes('rotate(90deg)') === true,
    { timeout: WAIT_MS },
    PNG.name,
  )
  await clickIconButton(w.page, '原始大小')
  await w.page.waitForFunction(
    (alt) => {
      const img = document.querySelector<HTMLImageElement>(`img[alt="${alt}"]`)
      const header = img?.parentElement?.parentElement?.querySelector('span.truncate')?.textContent ?? ''
      return img !== null && img.style.transform.includes('scale(1)') && header.includes('100%')
    },
    { timeout: WAIT_MS },
    PNG.name,
  )
  await clickIconButton(w.page, '适应窗口')
  console.log(`[fileViewer] 图片  放大 / 旋转 90° / 原始大小 / 适应窗口可用；截图 ${await w.shot('file-viewer-image')}`)

  // ─── 二、PDF 查看器 ────────────────────────────────────────────
  await clickTreeFile(w.page, path.join(workbench, PDF.name))
  await w.page.waitForFunction(
    () => {
      const canvas = document.querySelector<HTMLCanvasElement>('.wem-pdf-page canvas')
      if (canvas === null || canvas.width === 0) return false
      const context = canvas.getContext('2d')
      if (context === null) return false
      const data = context.getImageData(0, 0, canvas.width, canvas.height).data
      let ink = 0
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 3] > 0 && data[i] + data[i + 1] + data[i + 2] < 240) ink++
      }
      return ink > 200
    },
    { timeout: WAIT_MS },
  )
  const firstPage = await canvasInk(w.page)
  const toolbar = await w.page.evaluate(() => ({
    total: [...document.querySelectorAll<HTMLElement>('.wem-pdf .tabular-nums')]
      .map((element) => (element.textContent ?? '').trim())
      .find((text) => text.startsWith('/')) ?? '',
    page: document.querySelector<HTMLInputElement>('input[aria-label="页码"]')?.value ?? '',
    thumbs: document.querySelectorAll('nav[aria-label="页面缩略图"] button').length,
  }))
  assert.equal(toolbar.page, '1', '页码输入从第 1 页开始')
  assert.equal(toolbar.total, `/ ${PDF.pages}`, '工具条显示总页数')
  assert.equal(toolbar.thumbs, PDF.pages, '缩略图侧栏列出每一页')
  console.log(
    `[fileViewer] PDF    canvas ${firstPage.width}×${firstPage.height}、${firstPage.ink} 个墨点，页码 ${toolbar.page}${toolbar.total}，缩略图 ${toolbar.thumbs} 页`,
  )

  // 文本层：可选中，能拿到正文
  await w.page.waitForFunction(
    () => (document.querySelector('.wem-pdf .textLayer')?.textContent ?? '').includes('HELLO PDF WEM'),
    { timeout: WAIT_MS },
  )
  const selection = await w.page.evaluate(() => {
    const layer = document.querySelector('.wem-pdf .textLayer')
    if (layer === null) throw new Error('没有文本层')
    const span = [...layer.querySelectorAll<HTMLSpanElement>('span')].find((item) =>
      (item.textContent ?? '').includes('HELLO'),
    )
    if (span === undefined) throw new Error('文本层里没有 HELLO 那一段')
    const range = document.createRange()
    range.selectNodeContents(span)
    const current = window.getSelection()
    current?.removeAllRanges()
    current?.addRange(range)
    return { text: current?.toString() ?? '', userSelect: getComputedStyle(span).userSelect }
  })
  assert.equal(selection.userSelect, 'text', '文本层要可选中')
  assert.ok(selection.text.includes('HELLO'), `选中文本层拿得到正文：${selection.text}`)
  console.log(`[fileViewer] PDF    文本层可选：「${selection.text.trim()}」`)

  // 翻页：下一页 → 第 2 页（中文走随包 CMap），输入页码跳回第 1 页
  await clickIconButton(w.page, '下一页')
  await w.page.waitForFunction(
    () =>
      document.querySelector<HTMLInputElement>('input[aria-label="页码"]')?.value === '2' &&
      (document.querySelector('.wem-pdf .textLayer')?.textContent ?? '').includes('中文PDF文本'),
    { timeout: WAIT_MS },
  )
  const secondPage = await canvasInk(w.page)
  // 第 2 页用非嵌入的 STSong-Light + 预定义 CMap：字模靠系统字体顶，墨点少但仍有字；
  // 没取到 CMap 时整段中文解不出来、页面上是空白
  assert.ok(secondPage.ink > 100, `第 2 页中文画出来了（${secondPage.width}×${secondPage.height}、${secondPage.ink} 个墨点）`)
  console.log(`[fileViewer] PDF    下一页到第 2 页：文本层拿到「中文PDF文本」（CMap 取到），画布 ${secondPage.width}×${secondPage.height}、${secondPage.ink} 个墨点`)

  await w.page.evaluate(() => {
    const input = document.querySelector<HTMLInputElement>('input[aria-label="页码"]')
    if (input === null) throw new Error('没有页码输入框')
    input.focus()
  })
  await w.page.keyboard.down('Control')
  await w.page.keyboard.press('a')
  await w.page.keyboard.up('Control')
  await w.page.keyboard.type('1')
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(
    () =>
      document.querySelector<HTMLInputElement>('input[aria-label="页码"]')?.value === '1' &&
      (document.querySelector('.wem-pdf .textLayer')?.textContent ?? '').includes('HELLO PDF WEM'),
    { timeout: WAIT_MS },
  )
  console.log('[fileViewer] PDF    输入页码 1 跳回第 1 页')

  // 缩放：放大 → 原始大小 100% → 适合页 / 适合宽度
  const zoomBefore = await zoomReading(w.page)
  await clickIconButton(w.page, '放大')
  await w.page.waitForFunction(
    (previous) => {
      const label = [...document.querySelectorAll<HTMLElement>('.wem-pdf .tabular-nums')]
        .map((element) => (element.textContent ?? '').trim())
        .find((text) => text.endsWith('%'))
      return (label ?? '') !== previous
    },
    { timeout: WAIT_MS },
    zoomBefore,
  )
  const zoomAfter = await zoomReading(w.page)
  await clickPdfMore(w.page, '原始大小')
  await w.page.waitForFunction(
    () =>
      [...document.querySelectorAll<HTMLElement>('.wem-pdf .tabular-nums')].some(
        (element) => (element.textContent ?? '').trim() === '100%',
      ),
    { timeout: WAIT_MS },
  )
  await clickPdfMore(w.page, '适合整页')
  await w.page.waitForFunction(
    () =>
      [...document.querySelectorAll<HTMLElement>('.wem-pdf .tabular-nums')].some(
        (element) => (element.textContent ?? '').trim() !== '100%' && (element.textContent ?? '').trim().endsWith('%'),
      ),
    { timeout: WAIT_MS },
  )
  await clickPdfMore(w.page, '适合宽度')
  console.log(`[fileViewer] PDF    缩放 ${zoomBefore} → ${zoomAfter}，原始大小 100% / 适合页 / 适合宽度可用`)

  // 旋转 90°：画布长宽比翻转
  const beforeRotate = await canvasInk(w.page)
  await clickPdfMore(w.page, '旋转 90°')
  await w.page.waitForFunction(
    (previousHeight) => {
      const canvas = document.querySelector<HTMLCanvasElement>('.wem-pdf-page canvas')
      return canvas !== null && canvas.clientHeight !== previousHeight && canvas.clientHeight > canvas.clientWidth
    },
    { timeout: WAIT_MS },
    beforeRotate.height,
  )
  console.log(`[fileViewer] PDF    旋转 90° 后画布 ${beforeRotate.width}×${beforeRotate.height} → 竖向`)

  const shot = await w.shot('file-viewer-pdf')
  console.log(`[fileViewer] 截图  ${shot}`)
})

console.log(`\n文件查看器场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)
