/**
 * 长笔记帧率（生产构建，正式基线的 CI 版）：node e2e/perf-prod.ts
 *
 * 和 editor-perf.ts 量的是同一批文档、同一个场景（细节在 perfScenario.ts / longDoc.ts），
 * 唯一差别是 renderer 走 vite 生产构建（withWem 的 renderer: 'prod'）：浏览器拿到的是 React
 * 生产版，没有 jsxDEV 的 owner stack 开销，数字才是定验收用的。headless Edge 没有 GPU、绘制走
 * 软件光栅，绝对值仍比 Electron 真机大——最终拍板走 perf-electron.ts。
 *
 * 造文档走 blocks.insert_many：三篇（~1780 个顶层块）各不到一秒。
 */
import { withWem } from './harness.ts'
import { LONG_DOC_KINDS } from './longDoc.ts'
import { measureLongDoc, preparePerfWorkspace } from './perfScenario.ts'

const t0 = performance.now()

await withWem(
  async (w) => {
    const { workspace } = await preparePerfWorkspace(w)
    for (const kind of LONG_DOC_KINDS) {
      await measureLongDoc(w, workspace, kind)
    }
  },
  { renderer: 'prod' },
)

console.log(`\n长笔记帧率场景跑完（生产构建），总用时 ${Math.round(performance.now() - t0)} ms`)
