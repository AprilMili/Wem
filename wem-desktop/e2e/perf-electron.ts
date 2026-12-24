/**
 * 长笔记帧率（Electron 真机，最终拍板）：node e2e/perf-electron.ts
 *
 * 和 perf-prod.ts 量的是同一批文档、同一个场景（细节在 perfScenario.ts / longDoc.ts），
 * 差别只在壳：这里是真正的 Electron 窗口——真 GPU、真合成器、真帧节奏（真机能不能顶住 60 fps 由它说话）。
 * 主进程用 out/main/index.js（先跑一次 electron-vite build），renderer 仍是我们现建的生产构建
 * （withWem 的 renderer: 'prod' + app: 'electron'，经 ELECTRON_RENDERER_URL 交给主进程）；
 * daemon 还是自测台那个沙箱里的 release wem.exe。
 *
 * 起不来最常见的原因是本机已经开着一个桌面端（单实例锁），或者 out/main/index.js 没构建过——
 * 报错里会原样带上 Electron 自己的输出。
 */
import { withWem } from './harness.ts'
import { measureLongDoc, preparePerfWorkspace, selectedKinds } from './perfScenario.ts'

const t0 = performance.now()
const VIEWPORT = { width: 1440, height: 900 }

await withWem(
  async (w) => {
    const host = await w.page.evaluate(() => {
      const canvas = document.createElement('canvas')
      const gl = canvas.getContext('webgl')
      const info = gl?.getExtension('WEBGL_debug_renderer_info')
      return {
        width: window.innerWidth,
        height: window.innerHeight,
        ua: navigator.userAgent,
        gpu: gl !== null && info ? String(gl.getParameter(info.UNMASKED_RENDERER_WEBGL)) : '(拿不到 WebGL 渲染器)',
      }
    })
    // 窗口调成和浏览器里一样大（1440×900），测法的数字才对得上。
    // Browser.setWindowBounds 在 Electron 上不生效（窗口原样 800×600），再让渲染视口走 CDP 的
    // Emulation 定成 1440×900；不固定等多久，轮询到页面自己报的视口对了为止（最多 3 秒），
    // 调不动就按它现在的视口记下
    await w.page
      .createCDPSession()
      .then(async (cdp) => {
        const { windowId } = await cdp.send('Browser.getWindowForTarget')
        await cdp.send('Browser.setWindowBounds', { windowId, bounds: { ...VIEWPORT, windowState: 'normal' } })
        await cdp.detach()
      })
      .catch(() => {})
    await w.page.setViewport(VIEWPORT).catch(() => {})
    await w.page
      .waitForFunction(
        (width, height) => window.innerWidth === width && window.innerHeight === height,
        { timeout: 3_000 },
        VIEWPORT.width,
        VIEWPORT.height,
      )
      .catch(() => {})
    const viewport = await w.page.evaluate(() => ({ width: window.innerWidth, height: window.innerHeight }))
    console.log(`\nElectron 真机：视口 ${host.width}×${host.height}，GPU ${host.gpu}`)
    console.log(`           调过窗口与视口之后 innerWidth×innerHeight ${viewport.width}×${viewport.height}`)
    console.log(`           UA ${host.ua}`)
    const { workspace } = await preparePerfWorkspace(w)
    for (const kind of selectedKinds()) {
      await measureLongDoc(w, workspace, kind)
    }
  },
  { renderer: 'prod', app: 'electron' },
)

console.log(`\n长笔记帧率场景跑完（Electron 真机），总用时 ${Math.round(performance.now() - t0)} ms`)
