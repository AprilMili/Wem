/**
 * 长笔记帧率（开发服务器上的横比用）：node e2e/editor-perf.ts
 *
 * 三篇各约两千块的文档（内容在 longDoc.ts），每篇量打开 / 滚动 / 打字，细节见 perfScenario.ts。
 * 这里挂在 vite 开发服务器上（React 开发版）：数字被 jsxDEV 的 owner stack 抬了一个量级，
 * 只用来做同机两次改动之间的横比，不进验收。正式基线走：
 *   node e2e/perf-prod.ts       生产构建 + headless Edge（同一套探针）
 *   node e2e/perf-electron.ts   Electron 真机（最终拍板）
 */
import { withWem } from './harness.ts'
import { LONG_DOC_KINDS } from './longDoc.ts'
import { measureLongDoc, preparePerfWorkspace } from './perfScenario.ts'

const t0 = performance.now()

await withWem(async (w) => {
  const { workspace } = await preparePerfWorkspace(w)
  for (const kind of LONG_DOC_KINDS) {
    await measureLongDoc(w, workspace, kind)
  }
})

console.log(`\n长笔记帧率场景跑完（开发服务器，只作横比），总用时 ${Math.round(performance.now() - t0)} ms`)
