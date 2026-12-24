/**
 * 主题系统 e2e：启动首帧底色与当前模式一致、亮暗切换 <100ms 且不重载、切完落盘。
 *
 * 纯浏览器里没有 Electron 的 preload：window.wem 用替身接上（theme.bootstrap / theme.write 是主角，
 * 其余通道给空实现），由 evaluateOnNewDocument 在页面脚本之前装好，页面按真实的 bootstrap 路径起步。
 * 主进程 BrowserWindow.backgroundColor 的取值由 themeDocument.test.ts 以同一条 tokens.css 数值盯住。
 */
import { inflateSync } from 'node:zlib'
import { setTimeout as sleep } from 'node:timers/promises'
import { parseColor } from '../src/shared/color.ts'
import { parseTokensCss } from '../src/shared/themeDocument.ts'
import { builtinTokensCss } from '../src/renderer/test/themeFixtures.ts'
import { withWem, type Wem } from './harness.ts'

const TOKENS = parseTokensCss(builtinTokensCss())
const PIXEL = { x: 600, y: 120, width: 1, height: 1 }
const SWITCH_BUDGET_MS = 100
const CHANNEL_TOLERANCE = 3

type Rgb = [number, number, number]

function expectedBackground(mode: 'light' | 'dark'): Rgb {
  const color = parseColor(TOKENS[mode].colors.background ?? '')
  if (color === null) throw new Error(`tokens.css 的 ${mode} --background 认不出来`)
  return [Math.round(color.r), Math.round(color.g), Math.round(color.b)]
}

/** 1x1 截图原样解出像素（截图是 8 位 RGB / RGBA 的 PNG，单行单像素只有过滤字节 + 颜色通道） */
function pngPixel(png: Uint8Array): Rgb {
  const buffer = Buffer.from(png)
  let offset = 8
  let colorType = 6
  const chunks: Buffer[] = []
  while (offset < buffer.length) {
    const length = buffer.readUInt32BE(offset)
    const type = buffer.toString('ascii', offset + 4, offset + 8)
    const data = buffer.subarray(offset + 8, offset + 8 + length)
    if (type === 'IHDR') colorType = data[9] ?? 6
    if (type === 'IDAT') chunks.push(Buffer.from(data))
    offset += 12 + length
  }
  const raw = inflateSync(Buffer.concat(chunks))
  const channels = colorType === 6 ? 4 : 3
  if (raw.length < 1 + channels) throw new Error('截图里读不出像素')
  return [raw[1] ?? 0, raw[2] ?? 0, raw[3] ?? 0]
}

function near(actual: Rgb, expected: Rgb): boolean {
  return expected.every((channel, index) => Math.abs((actual[index] ?? 0) - channel) <= CHANNEL_TOLERANCE)
}

function show(color: Rgb): string {
  return `rgb(${color.join(', ')})`
}

/** 在页面脚本之前装好 window.wem 替身与首帧记录器（记录第一帧 rAF 时刻 <html> 的属性和 body 计算底色） */
async function seedBridge(w: Wem, setting: { id: string; mode: string }): Promise<void> {
  await w.page.evaluateOnNewDocument((initial: { id: string; mode: string }) => {
    const writes: unknown[] = []
    const noop = async (): Promise<void> => undefined
    const page = window as unknown as Record<string, unknown>
    page['__themeWrites'] = writes
    page['wem'] = {
      daemon: {
        status: async () => ({ kind: 'stopped' }),
        ensure: async () => ({ kind: 'stopped' }),
        restart: async () => ({ kind: 'stopped' }),
        onStatus: () => () => undefined,
      },
      window: {
        minimize: noop,
        toggleMaximize: noop,
        close: noop,
        state: async () => ({ maximized: false, fullScreen: false, systemControlsInset: 0 }),
        onState: () => () => undefined,
        onTrayToggle: () => () => undefined,
      },
      menu: { popup: noop, onAction: () => () => undefined },
      dialog: { openPath: async () => null },
      app: { platform: 'win32', homeDir: 'C:/Users/e2e', ensureDir: noop },
      layout: { read: async () => null, write: noop },
      theme: {
        read: async () => initial,
        write: async (value: unknown) => {
          writes.push(value)
        },
        bootstrap: () => initial,
      },
    }
    const record = (): void => {
      if (document.body === null) {
        requestAnimationFrame(record)
        return
      }
      const root = document.documentElement
      page['__firstFrame'] = {
        theme: root.dataset['theme'] ?? '',
        mode: root.dataset['mode'] ?? '',
        bodyBg: getComputedStyle(document.body).backgroundColor,
      }
    }
    requestAnimationFrame(record)
  }, setting)
}

interface FirstFrame {
  theme: string
  mode: string
  bodyBg: string
}

/** 以给定配置冷启动一次：截图采样首帧像素，再读出首帧 rAF 时记下的属性与底色 */
async function firstFrame(w: Wem, mode: 'light' | 'dark'): Promise<{ pixel: Rgb; frame: FirstFrame; composited: Rgb }> {
  await seedBridge(w, { id: 'wem', mode })
  await w.page.reload({ waitUntil: 'domcontentloaded' })
  const shot = await w.page.screenshot({ clip: { ...PIXEL, scale: 1 }, encoding: 'binary' })
  const pixel = pngPixel(shot)
  await w.page.waitForFunction(() => (window as unknown as { __firstFrame?: unknown }).__firstFrame !== undefined, {
    timeout: 30_000,
  })
  const frame = await w.page.evaluate(
    () => (window as unknown as { __firstFrame: FirstFrame }).__firstFrame,
  )
  const body = parseColor(frame.bodyBg)
  if (body === null) throw new Error(`首帧 body 底色认不出来：${frame.bodyBg}`)
  const composited: Rgb = [Math.round(body.r), Math.round(body.g), Math.round(body.b)]
  return { pixel, frame, composited }
}

async function waitForApp(w: Wem): Promise<void> {
  await w.page.waitForFunction(
    () => document.querySelector('button[title="设置"]') !== null,
    { timeout: 30_000 },
  )
}

async function openAppearance(w: Wem): Promise<void> {
  await w.page.evaluate(() => {
    const trigger = document.querySelector<HTMLButtonElement>('button[title="设置"]')
    if (trigger === null) throw new Error('找不到设置按钮')
    trigger.click()
  })
  await w.page.waitForFunction(
    () => [...document.querySelectorAll('nav[aria-label="设置分类"] button')].some((button) => button.textContent?.trim() === '外观'),
    { timeout: 30_000 },
  )
  await w.page.evaluate(() => {
    const nav = [...document.querySelectorAll<HTMLButtonElement>('nav[aria-label="设置分类"] button')]
    const tab = nav.find((button) => button.textContent?.trim() === '外观')
    if (tab === undefined) throw new Error('找不到外观分类')
    tab.click()
  })
  await w.page.waitForFunction(
    () => document.querySelector('[role="group"][aria-label="主题"]') !== null,
    { timeout: 30_000 },
  )
}

async function switchMode(
  w: Wem,
  label: '浅色' | '深色',
): Promise<{ elapsedMs: number; mode: string; writes: unknown[] }> {
  const elapsedMs = await w.page.evaluate(async (text: string) => {
    const group = document.querySelector('[role="group"][aria-label="主题"]')
    const button = [...(group?.querySelectorAll<HTMLButtonElement>('button') ?? [])].find(
      (candidate) => candidate.textContent?.trim() === text,
    )
    if (button === undefined) throw new Error(`找不到主题按钮：${text}`)
    const start = performance.now()
    button.click()
    await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
    return performance.now() - start
  }, label)
  await sleep(40)
  const state = await w.page.evaluate(() => ({
    mode: document.documentElement.dataset['mode'] ?? '',
    writes: (window as unknown as { __themeWrites: unknown[] }).__themeWrites,
  }))
  return { elapsedMs, mode: state.mode, writes: state.writes }
}

/** 设置弹框的遮罩盖着整页，采样像素前先关掉它（Esc 关，等对话框卸载完） */
async function closeSettings(w: Wem): Promise<void> {
  await w.page.keyboard.press('Escape')
  await w.page.waitForFunction(
    () => document.querySelector('[role="group"][aria-label="主题"]') === null,
    { timeout: 30_000 },
  )
}

async function currentPixel(w: Wem): Promise<Rgb> {
  const shot = await w.page.screenshot({ clip: { ...PIXEL, scale: 1 }, encoding: 'binary' })
  return pngPixel(shot)
}

// 首帧像素只在生产构建下有意义：开发服务器把 CSS 由 JS 注入，样式晚于第一帧
await withWem(async (w) => {
  let navigations = 0
  w.page.on('framenavigated', (frame) => {
    if (frame === w.page.mainFrame()) navigations += 1
  })

  // ─── 启动首帧：亮色配置 ───
  const lightLaunch = await firstFrame(w, 'light')
  const expectedLight = expectedBackground('light')
  if (lightLaunch.frame.mode !== 'light') throw new Error(`亮色首帧的 data-mode 是 ${lightLaunch.frame.mode}`)
  if (lightLaunch.frame.theme !== 'wem') throw new Error(`首帧的 data-theme 是 ${lightLaunch.frame.theme}`)
  if (!near(lightLaunch.pixel, expectedLight)) {
    throw new Error(`亮色首帧像素 ${show(lightLaunch.pixel)} 不等于 background ${show(expectedLight)}`)
  }
  if (!near(lightLaunch.composited, expectedLight)) {
    throw new Error(`亮色首帧 body 底色 ${show(lightLaunch.composited)} 不等于 background ${show(expectedLight)}`)
  }
  console.log(`首帧（亮）：像素 ${show(lightLaunch.pixel)} / body ${show(lightLaunch.composited)} / 期望 ${show(expectedLight)}`)

  await waitForApp(w)
  await openAppearance(w)
  const writesBefore = await w.page.evaluate(() => (window as unknown as { __themeWrites: unknown[] }).__themeWrites.length)
  const navBefore = navigations

  // ─── 亮 → 暗：计时、不重载、落盘 ───
  const toDark = await switchMode(w, '深色')
  const expectedDark = expectedBackground('dark')
  if (toDark.mode !== 'dark') throw new Error(`点深色后 data-mode 是 ${toDark.mode}`)
  if (toDark.elapsedMs >= SWITCH_BUDGET_MS) throw new Error(`亮→暗切换耗时 ${toDark.elapsedMs.toFixed(1)}ms，超过 ${SWITCH_BUDGET_MS}ms`)
  if (navigations !== navBefore) throw new Error('亮→暗切换期间页面重载了')
  const writeAfterDark = toDark.writes[writesBefore]
  if (JSON.stringify(writeAfterDark) !== JSON.stringify({ id: 'wem', mode: 'dark' })) {
    throw new Error(`亮→暗没有把 {id:wem, mode:dark} 交给 theme.write：${JSON.stringify(writeAfterDark)}`)
  }
  await closeSettings(w)
  const darkPixel = await currentPixel(w)
  if (!near(darkPixel, expectedDark)) {
    throw new Error(`亮→暗后像素 ${show(darkPixel)} 不等于 background ${show(expectedDark)}`)
  }
  console.log(`亮→暗：${toDark.elapsedMs.toFixed(1)}ms 无重载，像素 ${show(darkPixel)}，落盘 ${JSON.stringify(writeAfterDark)}`)

  // ─── 暗 → 亮：计时、不重载、落盘 ───
  await openAppearance(w)
  const toLight = await switchMode(w, '浅色')
  if (toLight.mode !== 'light') throw new Error(`点浅色后 data-mode 是 ${toLight.mode}`)
  if (toLight.elapsedMs >= SWITCH_BUDGET_MS) throw new Error(`暗→亮切换耗时 ${toLight.elapsedMs.toFixed(1)}ms，超过 ${SWITCH_BUDGET_MS}ms`)
  if (navigations !== navBefore) throw new Error('暗→亮切换期间页面重载了')
  const writeAfterLight = toLight.writes[writesBefore + 1]
  if (JSON.stringify(writeAfterLight) !== JSON.stringify({ id: 'wem', mode: 'light' })) {
    throw new Error(`暗→亮没有把 {id:wem, mode:light} 交给 theme.write：${JSON.stringify(writeAfterLight)}`)
  }
  await closeSettings(w)
  const lightPixel = await currentPixel(w)
  if (!near(lightPixel, expectedLight)) {
    throw new Error(`暗→亮后像素 ${show(lightPixel)} 不等于 background ${show(expectedLight)}`)
  }
  console.log(`暗→亮：${toLight.elapsedMs.toFixed(1)}ms 无重载，像素 ${show(lightPixel)}，落盘 ${JSON.stringify(writeAfterLight)}`)

  // ─── 启动首帧：暗色配置（下次启动读到的就是暗） ───
  const darkLaunch = await firstFrame(w, 'dark')
  if (darkLaunch.frame.mode !== 'dark') throw new Error(`暗色首帧的 data-mode 是 ${darkLaunch.frame.mode}`)
  if (!near(darkLaunch.pixel, expectedDark)) {
    throw new Error(`暗色首帧像素 ${show(darkLaunch.pixel)} 不等于 background ${show(expectedDark)}`)
  }
  if (!near(darkLaunch.composited, expectedDark)) {
    throw new Error(`暗色首帧 body 底色 ${show(darkLaunch.composited)} 不等于 background ${show(expectedDark)}`)
  }
  console.log(`首帧（暗）：像素 ${show(darkLaunch.pixel)} / body ${show(darkLaunch.composited)} / 期望 ${show(expectedDark)}`)

  console.log('主题 e2e 全部通过')
}, { renderer: 'prod' })