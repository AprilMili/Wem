/**
 * 阶段一样张截图：用 puppeteer-core（与 e2e/harness.ts 同一个库）打开 mock/*.html，
 * 生成提案亮/暗全屏、提案标签条特写；并生成并排对照板。
 * 跑法：node docs/06-clients/desktop/assets/capture-mock.mjs
 */

import { existsSync } from 'node:fs'
import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import puppeteer from '../../../../wem-desktop/node_modules/puppeteer-core/lib/puppeteer/puppeteer-core.js'

const HERE = path.dirname(fileURLToPath(import.meta.url))
const MOCK = path.join(HERE, 'mock')
const OUT = path.join(HERE, 'proposed')
const SCALE = 1

function findBrowser() {
  const roots = ['ProgramFiles(x86)', 'ProgramFiles', 'LOCALAPPDATA']
    .map((key) => process.env[key])
    .filter((root) => root !== undefined)
  const candidates = [
    ...roots.map((root) => path.join(root, 'Microsoft', 'Edge', 'Application', 'msedge.exe')),
    ...roots.map((root) => path.join(root, 'Google', 'Chrome', 'Application', 'chrome.exe')),
  ]
  const found = candidates.find((file) => existsSync(file))
  if (found === undefined) throw new Error(`没有找到 Edge 或 Chrome：${candidates.join('；')}`)
  return found
}

const browser = await puppeteer.launch({
  executablePath: findBrowser(),
  headless: true,
  args: ['--allow-file-access-from-files', '--force-color-profile=srgb', '--font-render-hinting=none'],
})

async function open(name, width, height) {
  const page = await browser.newPage()
  await page.setViewport({ width, height, deviceScaleFactor: SCALE })
  await page.goto(pathToFileURL(path.join(MOCK, name)).href, { waitUntil: 'networkidle0' })
  await page.evaluate(() => document.fonts.ready.then(() => true))
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))))
  return page
}

async function setMode(page, mode) {
  await page.evaluate((next) => {
    document.documentElement.dataset.mode = next
    document.body.dataset.mode = next
  }, mode)
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))))
}

await mkdir(OUT, { recursive: true })

// 1) 全屏样张：1440×900
const index = await open('index.html', 1440, 900)
await setMode(index, 'light')
await index.screenshot({ path: path.join(OUT, 'proposed-light.png') })
await index.screenshot({
  path: path.join(OUT, 'proposed-tabstrip-light.png'),
  clip: { x: 288, y: 36, width: 844, height: 58 },
})
await setMode(index, 'dark')
await index.screenshot({ path: path.join(OUT, 'proposed-dark.png') })
await index.screenshot({
  path: path.join(OUT, 'proposed-tabstrip-dark.png'),
  clip: { x: 288, y: 36, width: 844, height: 58 },
})
await index.close()

// 2) 标签页规格样张：1280 宽，整页
const tabs = await open('tabs.html', 1280, 900)
await setMode(tabs, 'light')
await tabs.screenshot({ path: path.join(OUT, 'tabs-light.png'), fullPage: true })
await setMode(tabs, 'dark')
await tabs.screenshot({ path: path.join(OUT, 'tabs-dark.png'), fullPage: true })
await tabs.close()

// 3) 并排对照板：现状 vs 提案（亮 / 暗）+ 标签条特写
const boardHtml = `<!doctype html><html><head><meta charset="utf-8"><style>
  *{box-sizing:border-box} body{margin:0;padding:28px 32px;background:#e9e7e3;font-family:'Microsoft YaHei',sans-serif;color:#1f1a15;width:1520px}
  h1{margin:0 0 4px;font-size:18px;font-weight:600} p{margin:0 0 20px;font-size:12px;color:#5a544e}
  .row{display:grid;grid-template-columns:1fr 1fr;gap:16px;margin-bottom:22px}
  .cell{background:#fff;border:1px solid #d4d0cb;border-radius:8px;overflow:hidden;box-shadow:0 2px 10px rgba(0,0,0,.06)}
  .cell img{display:block;width:100%;height:auto}
  .cap{padding:8px 12px;font-size:12px;display:flex;justify-content:space-between;border-bottom:1px solid #e6e3de}
  .cap b{font-weight:600}
  .cap span{color:#6b655f}
  .row.tabs img{width:100%}
  .row.tabs .cell img{object-fit:cover}
  h2{font-size:14px;margin:18px 0 8px;font-weight:600}
</style></head><body>
  <h1>会话标签页与主题：现状 vs 提案</h1>
  <p>上排亮色、下排暗色；左为现状（e2e 沙箱 7 个会话标签，右侧栏收着，1440×900，条宽 1084），右为提案样张（同分辨率、同布局骨架，右侧知识库展开，中心 844）。</p>
  <div class="row">
    <div class="cell"><div class="cap"><b>现状 · 亮色</b><span>surface-2 条 / 下划线激活 / 12px 字</span></div><img src="../current/current-tabs-light.png"></div>
    <div class="cell"><div class="cap"><b>提案 · 亮色</b><span>浮起 28px 药丸 / 底色+字重 / 13px 字</span></div><img src="proposed-light.png"></div>
  </div>
  <div class="row">
    <div class="cell"><div class="cap"><b>现状 · 暗色</b><span>近纯黑底 / 白下划线 / 无层级</span></div><img src="../current/current-tabs-dark.png"></div>
    <div class="cell"><div class="cap"><b>提案 · 暗色</b><span>暖黑 #161310 / 层级越高越亮 / 弱强调</span></div><img src="proposed-dark.png"></div>
  </div>
  <h2>标签栏特写（现状右侧栏收着、条宽 1084，7 标签仍溢出 1173；双侧栏展开时中心 844，问题更重）</h2>
  <div class="row">
    <div class="cell"><div class="cap"><b>现状 · 亮色</b><span>左端被裁，无溢出提示</span></div><img src="../current/current-tabstrip-light.png"></div>
    <div class="cell"><div class="cap"><b>提案 · 亮色</b><span>右缘渐隐 + 常驻「全部标签」按钮</span></div><img src="proposed-tabstrip-light.png"></div>
  </div>
  <div class="row">
    <div class="cell"><div class="cap"><b>现状 · 暗色</b><span>激活标签与内容同黑</span></div><img src="../current/current-tabstrip-dark.png"></div>
    <div class="cell"><div class="cap"><b>提案 · 暗色</b><span>活跃标签从条上浮起 1 级</span></div><img src="proposed-tabstrip-dark.png"></div>
  </div>
</body></html>`

const board = await browser.newPage()
await board.setViewport({ width: 1520, height: 900, deviceScaleFactor: SCALE })
const boardFile = path.join(OUT, 'board-full.html')
await writeFile(boardFile, boardHtml, 'utf8')
await board.goto(pathToFileURL(boardFile).href, { waitUntil: 'networkidle0' })
await board.evaluate(() => document.fonts.ready.then(() => true))
await board.screenshot({ path: path.join(OUT, 'board-full.png'), fullPage: true })
await board.close()

// 4) 标签规格并排：亮 / 暗
const tabBoard = `<!doctype html><html><head><meta charset="utf-8"><style>
  *{box-sizing:border-box} body{margin:0;padding:28px 32px;background:#e9e7e3;font-family:'Microsoft YaHei',sans-serif;color:#1f1a15;width:1360px}
  h1{margin:0 0 16px;font-size:18px;font-weight:600}
  .card{background:#fff;border:1px solid #d4d0cb;border-radius:8px;overflow:hidden;margin-bottom:18px;box-shadow:0 2px 10px rgba(0,0,0,.06)}
  .cap{padding:8px 12px;font-size:12px;border-bottom:1px solid #e6e3de}
  .card img{display:block;width:100%;height:auto}
</style></head><body>
  <h1>标签页规格样张 · 亮 / 暗</h1>
  <div class="card"><div class="cap">亮色：八标签条 / 溢出 / 状态谱 / 拖拽落点</div><img src="tabs-light.png"></div>
  <div class="card"><div class="cap">暗色：同结构，表面层级与状态色取暗色半边</div><img src="tabs-dark.png"></div>
</body></html>`

const tabBoardPage = await browser.newPage()
await tabBoardPage.setViewport({ width: 1360, height: 900, deviceScaleFactor: SCALE })
const tabBoardFile = path.join(OUT, 'board-tabs.html')
await writeFile(tabBoardFile, tabBoard, 'utf8')
await tabBoardPage.goto(pathToFileURL(tabBoardFile).href, { waitUntil: 'networkidle0' })
await tabBoardPage.evaluate(() => document.fonts.ready.then(() => true))
await tabBoardPage.screenshot({ path: path.join(OUT, 'board-tabs.png'), fullPage: true })
await tabBoardPage.close()

await browser.close()
console.log('已输出到', OUT)
