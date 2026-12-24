/**
 * 对话与外壳的审计读数（截图 + 量出来的数字）：node e2e/chatAudit.ts <before|after>
 *
 * 一次跑完四屏：个人空间空态、一段长对话（含工具卡 / 审批 / 提问）、工作台多窗格、窄宽度；
 * 再跑一遍暗色。每屏读三样：
 *   - 几何：各栏的 x/y/w/h、滚动容器与内容列的宽度（滚动条出现不跳就看这两个数）；
 *   - 字号：流式正文（.prose）与落定正文（.wem-blocks）的字号、工具卡参数、提示行；
 *   - 对比度：拿 canvas 把「前景色叠在真实背景色上」画出来，按 WCAG 算比值
 *     （颜色可能是 oklch / color-mix / rgb，直接交给画布解，不自己解析）。
 *
 * 结果写成 e2e/shots/chat-<tag>.json 并打到 stdout；截图是 e2e/shots/chat-<tag>-*.png。
 */
import { writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import {
  busyConversation,
  injectFixture,
  longConversation,
  openBlankChat,
  openChatTab,
  prepareFolders,
  splitActivePane,
  type Fixture,
} from './chatFixtures.ts'

const TAG = process.argv[2] ?? 'before'
const shot = (w: { shot(name: string): Promise<string> }, name: string): Promise<string> => w.shot(`chat-${TAG}-${name}`)

function busy(): Fixture {
  // 长历史 + 一屏最满的尾巴：工具卡（含 diff）在上面，审批与提问贴在输入区上方
  const history = longConversation(10).entries
  const tail = busyConversation()
  return { ...tail, entries: [...history, ...tail.entries] }
}

function streaming(): Fixture {
  const base = longConversation(6)
  base.entries.push({
    kind: 'assistant',
    id: 'a-stream',
    blocks: [
      {
        kind: 'text',
        text: '这段还在流式：落定前走 markdown，落定后换成块树，两边的字号应当一样。\n\n第二段：段落之间要有缝，列表要有记号。\n\n- 第一条\n- 第二条',
      },
    ],
  })
  return { ...base, streaming: true, activity: '正在执行 shell_exec…' }
}

await withWem(async (w) => {
  const page = w.page
  const report: Record<string, unknown> = {}

  await prepareFolders(w, 'light')
  await shot(w, '01-personal-empty')

  // 侧栏列表有三条会话（列表要看着满，不是空的）
  for (let i = 0; i < 3; i++) await w.rpc('sessions.create', { folder: w.workspaceDir })
  await page.reload({ waitUntil: 'load' })
  await page.waitForFunction(() => document.getElementById('root')?.childElementCount !== 0)
  await sleep(900)
  await shot(w, '02-personal-list')
  report['list'] = await measureList(page)

  // 打开一块空白对话
  const tab1 = await openBlankChat(page)
  await shot(w, '03-chat-empty')
  report['emptyChat'] = await measureChat(page, { withOverflow: false })

  // 长对话 + 审批 + 提问
  await injectFixture(page, tab1, busy())
  await page.evaluate(scrollToBottom)
  await sleep(250)
  await shot(w, '04-chat-busy-bottom')
  report['busyChat'] = await measureChat(page, { withOverflow: true })
  await page.evaluate(scrollToTop)
  await sleep(200)
  await shot(w, '05-chat-busy-top')

  // 流式那一段：.prose 与 .wem-blocks 同时在场，字号各量一遍
  await injectFixture(page, tab1, streaming())
  await page.evaluate(scrollToBottom)
  await sleep(250)
  await shot(w, '06-chat-streaming')
  report['streamingChat'] = await measureChat(page, { withOverflow: true })

  // 暗色：同一屏再量对比度
  await page.evaluate(() => document.documentElement.classList.add('dark'))
  await injectFixture(page, tab1, busy())
  await page.evaluate(scrollToBottom)
  await sleep(300)
  await shot(w, '07-chat-busy-dark')
  report['busyDark'] = await measureContrast(page)
  await page.evaluate(() => document.documentElement.classList.remove('dark'))

  // 第二个对话标签，然后横着拆成两个窗格
  const tab2 = await openChatTab(page)
  await injectFixture(page, tab2, longConversation(6))
  await page.evaluate(scrollToBottom)
  await sleep(300)
  await splitActivePane(page)
  await page.evaluate(scrollToBottom)
  await sleep(300)
  await shot(w, '08-workbench-two-panes')
  report['twoPanes'] = await measureLayout(page)

  // 窄宽度（1024 与 820）：两栏并排之后对话列还剩多少
  await page.setViewport({ width: 1024, height: 720 })
  await sleep(350)
  await shot(w, '09-narrow-1024')
  report['narrow1024'] = await measureLayout(page)
  await page.setViewport({ width: 820, height: 700 })
  await sleep(350)
  await shot(w, '10-narrow-820')
  report['narrow820'] = await measureLayout(page)
  await page.setViewport({ width: 1440, height: 900 })

  const file = path.join(import.meta.dirname, 'shots', `chat-${TAG}.json`)
  await writeFile(file, JSON.stringify(report, null, 2))
  console.log(JSON.stringify(report, null, 2))
  console.log(`\n读数写到 ${file}`)
})

// ─── 页面侧动作 ──────────────────────────────────────────────────

function scrollToBottom(): void {
  const el = document.querySelector('.chat-entries')?.parentElement as HTMLElement | null
  if (el !== null) el.scrollTop = el.scrollHeight
}

function scrollToTop(): void {
  const el = document.querySelector('.chat-entries')?.parentElement as HTMLElement | null
  if (el !== null) el.scrollTop = 0
}

// ─── 页面侧读数 ──────────────────────────────────────────────────

interface Box {
  x: number
  y: number
  w: number
  h: number
}

async function measureList(page: Page): Promise<unknown> {
  return await page.evaluate(() => {
    const box = (el: Element | null): Box | null => {
      if (el === null) return null
      const r = el.getBoundingClientRect()
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) }
    }
    const rows = Array.from(document.querySelectorAll('ul > li > button')) as HTMLElement[]
    const style = rows[0] === undefined ? null : getComputedStyle(rows[0])
    return {
      rows: rows.length,
      rowBox: box(rows[0] ?? null),
      rowFont: style?.fontSize ?? null,
      rowColor: style?.color ?? null,
      sidebarHeader: box(document.querySelector('aside, [class*="border-b"]')),
      listItems: rows.slice(0, 4).map((row) => row.innerText.replace(/\n/g, ' | ')),
    }
  })
}

async function measureLayout(page: Page): Promise<unknown> {
  return await page.evaluate(() => {
    const box = (el: Element | null): Box | null => {
      if (el === null) return null
      const r = el.getBoundingClientRect()
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) }
    }
    const titlebar = document.querySelector('.app-drag')
    const tablists = Array.from(document.querySelectorAll('[role="tablist"], .flex.h-9'))
    const strips = Array.from(document.querySelectorAll('div')).filter((el) => {
      const style = getComputedStyle(el)
      return style.height === '36px' && style.overflowX !== 'visible'
    })
    const scrollers = Array.from(document.querySelectorAll('.chat-entries')).map((entries) => {
      const scroller = entries.parentElement as HTMLElement
      return {
        entries: box(entries),
        scroller: box(scroller),
        clientWidth: scroller.clientWidth,
        offsetWidth: scroller.offsetWidth,
        scrollHeight: scroller.scrollHeight,
        clientHeight: scroller.clientHeight,
        gutter: getComputedStyle(scroller).scrollbarGutter,
      }
    })
    return {
      viewport: { w: window.innerWidth, h: window.innerHeight },
      titlebar: box(titlebar),
      tabStripCount: strips.length + tablists.length,
      strips: strips.map(box),
      scrollers,
      lines: countLines(),
      leftEdges: countLeftEdges(),
    }

    /** 一屏里文字（最内层的文字元素）落在几条不同的左边缘上：牛津尺子说超过 4–5 条就是乱 */
    function countLeftEdges(): { count: number; values: string[]; bubbleCount: number } {
      const root = document.getElementById('root')
      if (root === null) return { count: 0, values: [], bubbleCount: 0 }
      const tally = new Map<number, number>()
      const bubbleTally = new Set<number>()
      for (const el of Array.from(root.querySelectorAll('*'))) {
        if (el.children.length > 0) continue
        if ((el.textContent ?? '').trim() === '') continue
        const rect = el.getBoundingClientRect()
        if (rect.width === 0 || rect.height === 0) continue
        const x = Math.round(rect.left)
        // 用户气泡右对齐，它的左边缘跟着文字长度走，不是一条对齐线：单列出来不算进条数
        if (el.closest('.chat-user') !== null) bubbleTally.add(x)
        else tally.set(x, (tally.get(x) ?? 0) + 1)
      }
      const sorted = [...tally.entries()].filter(([, n]) => n >= 2).sort((a, b) => a[0] - b[0])
      return { count: sorted.length, values: sorted.map(([x, n]) => `${x}×${n}`), bubbleCount: bubbleTally.size }
    }

    /** 这一屏看得见的硬线（横竖分割线 + 四边框）：按侧边数，按元素归并 */
    function countLines(): { sides: number; boxes: number; top: Array<{ key: string; count: number }> } {
      const alphaOf = (color: string): number => {
        const slash = color.match(/\/\s*([\d.]+)(%?)\s*\)/)
        if (slash !== null) {
          const value = Number(slash[1])
          return slash[2] === '%' ? value / 100 : value
        }
        const rgba = color.match(/rgba?\(([^)]+)\)/)
        if (rgba !== null) {
          const parts = rgba[1].split(/[,\s/]+/).filter(Boolean)
          return parts.length >= 4 ? Number(parts[3]) : 1
        }
        return 1
      }
      const tally = new Map<string, number>()
      let sides = 0
      let boxes = 0
      const root = document.getElementById('root')
      if (root === null) return { sides, boxes, top: [] }
      for (const el of Array.from(root.querySelectorAll('*'))) {
        const style = getComputedStyle(el)
        const rect = el.getBoundingClientRect()
        if (rect.width === 0 || rect.height === 0) continue
        let visible = 0
        const kinds: string[] = []
        const sideList: Array<[string, string, string, string]> = [
          ['top', style.borderTopWidth, style.borderTopStyle, style.borderTopColor],
          ['right', style.borderRightWidth, style.borderRightStyle, style.borderRightColor],
          ['bottom', style.borderBottomWidth, style.borderBottomStyle, style.borderBottomColor],
          ['left', style.borderLeftWidth, style.borderLeftStyle, style.borderLeftColor],
        ]
        for (const [side, width, borderStyle, color] of sideList) {
          if (borderStyle === 'none' || parseFloat(width) <= 0) continue
          if (alphaOf(color) < 0.02) continue
          visible++
          sides++
          kinds.push(side)
        }
        if (visible >= 2) boxes++
        if (visible > 0) {
          const key = `${el.tagName.toLowerCase()}.${(el.getAttribute('class') ?? '').split(/\s+/).filter((c) => c.includes('border')).join(' ')}`
          tally.set(key, (tally.get(key) ?? 0) + 1)
        }
      }
      return {
        sides,
        boxes,
        top: [...tally.entries()].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([key, count]) => ({ key, count })),
      }
    }
  })
}

async function measureContrast(page: Page): Promise<unknown> {
  return await page.evaluate(() => {
    const canvas = document.createElement('canvas')
    canvas.width = 1
    canvas.height = 1
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    if (ctx === null) throw new Error('拿不到 2d context')

    function paint(colors: string[]): [number, number, number] {
      ctx!.clearRect(0, 0, 1, 1)
      ctx!.fillStyle = '#ffffff'
      ctx!.fillRect(0, 0, 1, 1)
      for (const color of colors) {
        ctx!.fillStyle = color
        ctx!.fillRect(0, 0, 1, 1)
      }
      const data = ctx!.getImageData(0, 0, 1, 1).data
      return [data[0] ?? 0, data[1] ?? 0, data[2] ?? 0]
    }
    function bgChain(el: Element): string[] {
      const chain: string[] = []
      let node: Element | null = el
      while (node !== null) {
        const color = getComputedStyle(node).backgroundColor
        if (color !== '' && color !== 'transparent' && color !== 'rgba(0, 0, 0, 0)') chain.push(color)
        node = node.parentElement
      }
      chain.reverse()
      return chain
    }
    function luminance([r, g, b]: [number, number, number]): number {
      const channel = (value: number): number => {
        const n = value / 255
        return n <= 0.03928 ? n / 12.92 : Math.pow((n + 0.055) / 1.055, 2.4)
      }
      return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }
    function contrastOf(el: Element): { ratio: number; color: string; bg: string; fontSize: string; text: string } {
      const style = getComputedStyle(el)
      const bg = bgChain(el)
      const bgPixel = paint(bg)
      const fgPixel = paint([...bg, style.color])
      const l1 = luminance(fgPixel)
      const l2 = luminance(bgPixel)
      return {
        ratio: Math.round(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)) * 100) / 100,
        color: style.color,
        bg: bg.at(-1) ?? 'none',
        fontSize: style.fontSize,
        text: (el.textContent ?? '').trim().slice(0, 28),
      }
    }

    /** 一段文字在页面上的元素：按 CSS 选择器或 XPath（文字类的按内容找，不绑类名） */
    const find = (probe: { selector?: string; xpath?: string }): Element | null => {
      if (probe.selector !== undefined) return document.querySelector(probe.selector)
      if (probe.xpath === undefined) return null
      const hit = document.evaluate(probe.xpath, document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null)
      const node = hit.singleNodeValue
      return node instanceof Element ? node : null
    }
    const probes: Array<{ label: string; selector?: string; xpath?: string }> = [
      { label: '助手正文（块树）', xpath: '//div[contains(@class,"wem-paragraph")][contains(.,"这一条是助手正文")]' },
      { label: '流式 markdown 正文', xpath: '//p[contains(.,"这段还在流式")]' },
      { label: '用户气泡正文', selector: '.chat-user p' },
      { label: '工具卡工具名', selector: '.chat-tool .font-medium' },
      { label: '工具卡参数摘要', selector: '.chat-tool .font-mono' },
      { label: 'diff 新增行（success 底）', selector: '.chat-tool [class*="bg-success/10"]' },
      { label: 'diff 删除行（danger 底）', selector: '.chat-tool [class*="bg-danger/10"]' },
      { label: 'diff 段头', xpath: '//div[contains(@class,"chat-tool")]//div[starts-with(normalize-space(.),"@@")]' },
      { label: '提示行（notice）', xpath: '//div[contains(@class,"chat-entries")]/div[contains(.,"后台任务")]' },
      { label: '错误行', xpath: '//div[contains(@class,"chat-entries")]/div[contains(@class,"bg-danger")]' },
      { label: '进行时状态行', xpath: '//div[contains(.,"正在执行")][contains(@class,"text-xs")]' },
      { label: '完全访问提示', selector: '[title^="Bypass"]' },
      { label: '审批说明', xpath: '//p[contains(.,"权限规则里的")]' },
      { label: '提问选项（未选中）', xpath: '//button[contains(.,"只改外壳")]' },
      { label: '审批卡「允许」按钮', xpath: '//button[normalize-space(.)="允许"]' },
      { label: '审批卡「拒绝」按钮', xpath: '//button[contains(normalize-space(.),"拒绝")]' },
      { label: '快捷键提示行', xpath: '//div[span[starts-with(text(),"Enter 发送")]]' },
      { label: '输入框 placeholder', selector: 'textarea' },
      { label: '上下文用量文字', selector: '[title^="上下文 "] span' },
      { label: '工具卡「查看参数」', xpath: '//button[normalize-space(.)="查看参数"]' },
    ]
    const readings: Array<{ label: string; selector: string } & ReturnType<typeof contrastOf> | { label: string; selector: string; missing: true }> = []
    for (const probe of probes) {
      const name = probe.selector ?? probe.xpath ?? ''
      const el = find(probe)
      if (el === null) {
        readings.push({ label: probe.label, selector: name, missing: true })
        continue
      }
      readings.push({ label: probe.label, selector: name, ...contrastOf(el) })
    }

    // 只量得出计算色、页面上此刻没有的元素（任务输出提示这类），用同名的类现场造一个探针
    const synthetic: Array<{ label: string; className: string; parentClassName: string }> = [
      { label: 'warning 文字在 warning/10 底上', className: 'text-xs text-warning', parentClassName: 'bg-warning/10' },
      { label: 'danger 文字在 danger/10 底上', className: 'text-xs text-danger', parentClassName: 'bg-danger/10' },
      { label: 'success 文字在 success/10 底上', className: 'text-xs text-success', parentClassName: 'bg-success/10' },
      { label: 'subtle-foreground 在 surface-1 上', className: 'text-xs text-subtle-foreground', parentClassName: 'bg-background' },
      { label: 'subtle-foreground 在 surface-2 上', className: 'text-xs text-subtle-foreground', parentClassName: 'bg-surface-2' },
      { label: 'subtle-foreground 在 muted/40 上', className: 'text-xs text-subtle-foreground', parentClassName: 'bg-muted/40' },
      { label: '任务卡输出（muted/70 底上的正文）', className: 'text-xs text-foreground', parentClassName: 'bg-muted/70' },
      { label: 'muted-foreground 在 muted/40 底上', className: 'text-xs text-muted-foreground', parentClassName: 'bg-muted/40' },
    ]
    const host = document.createElement('div')
    host.style.cssText = 'position:fixed;left:-9999px;top:0;width:200px'
    document.body.appendChild(host)
    for (const probe of synthetic) {
      const parent = document.createElement('div')
      parent.className = probe.parentClassName
      const child = document.createElement('span')
      child.className = probe.className
      child.textContent = '探针'
      parent.appendChild(child)
      host.appendChild(parent)
      readings.push({ label: probe.label, selector: `.${probe.className.replace(/ /g, '.')}`, ...contrastOf(child) })
    }
    host.remove()

    return { readings }
  })
}

async function measureChat(page: Page, options: { withOverflow: boolean }): Promise<unknown> {
  const layout = await measureLayout(page)
  const contrast = await measureContrast(page)
  const typography = await page.evaluate(() => {
    const fontOf = (selector: string): string | null => {
      const el = document.querySelector(selector)
      return el === null ? null : getComputedStyle(el).fontSize
    }
    const fontOfXPath = (xpath: string): string | null => {
      const hit = document.evaluate(xpath, document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null)
      const el = hit.singleNodeValue
      return el instanceof Element ? getComputedStyle(el).fontSize : null
    }
    const box = (el: Element | null): Box | null => {
      if (el === null) return null
      const r = el.getBoundingClientRect()
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) }
    }
    const entries = document.querySelector('.chat-entries')
    const scroller = entries?.parentElement as HTMLElement | null
    const composer = document.querySelector('textarea')?.closest('div[class*="rounded-lg"]') ?? null
    const header = document.querySelector('.chat-entries')?.closest('div[class*="flex"]')?.previousElementSibling ?? null

    // 对话流里所有看得见的文字：字号种类与颜色种类（一屏最多三种文字颜色）
    const textNodes: Element[] = []
    const walker = document.createTreeWalker(document.querySelector('.chat-entries') ?? document.body, NodeFilter.SHOW_TEXT)
    for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
      if ((node.textContent ?? '').trim() === '') continue
      const parent = node.parentElement
      if (parent === null) continue
      const rect = parent.getBoundingClientRect()
      if (rect.width === 0 || rect.height === 0) continue
      textNodes.push(parent)
    }
    const sizes = new Map<string, number>()
    const colors = new Map<string, number>()
    for (const el of textNodes) {
      const style = getComputedStyle(el)
      sizes.set(style.fontSize, (sizes.get(style.fontSize) ?? 0) + 1)
      colors.set(style.color, (colors.get(style.color) ?? 0) + 1)
    }

    const body = document.querySelector('.chat-entries .wem-blocks .wem-paragraph') ?? document.querySelector('.chat-entries p')
    const bodyStyle = body === null ? null : getComputedStyle(body)
    const bodyWidth = body === null ? 0 : body.getBoundingClientRect().width
    return {
      boxes: {
        scroller: box(scroller),
        entries: box(entries),
        composer: box(composer),
        chatHeader: box(header),
      },
      fonts: {
        prose: fontOf('.chat-entries .leading-relaxed p'),
        blocks: fontOf('.chat-entries .wem-blocks .wem-paragraph'),
        userBubble: fontOf('.chat-user p'),
        toolArgsSummary: fontOf('.chat-tool .font-mono'),
        hintRow: fontOfXPath('//div[span[starts-with(text(),"Enter 发送")]]'),
        textarea: fontOf('textarea'),
      },
      body: bodyStyle === null ? null : {
        fontSize: bodyStyle.fontSize,
        charsPerLine: Math.floor(bodyWidth / parseFloat(bodyStyle.fontSize)),
        width: Math.round(bodyWidth),
      },
      distinctFontSizes: Object.fromEntries([...sizes.entries()].sort((a, b) => parseFloat(a[0]) - parseFloat(b[0]))),
      distinctColors: Object.fromEntries([...colors.entries()].sort((a, b) => b[1] - a[1])),
      hasOverflow: scroller === null ? null : scroller.scrollHeight > scroller.clientHeight,
    }
  })
  return { layout, typography, contrast, withOverflow: options.withOverflow }
}
