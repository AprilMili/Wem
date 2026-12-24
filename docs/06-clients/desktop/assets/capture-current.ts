/**
 * 阶段一：截「现状」的标签栏与整屏（亮 / 暗）到 docs/06-clients/desktop/assets/current/。
 * 跑法：在 wem-desktop 目录下，先设 WEM_DAEMON_BIN，然后 node ../docs/.../capture-current.ts。
 * 这是设计取证脚本，不进产品源码。
 */

import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { withWem, type Wem } from '../../../../wem-desktop/e2e/harness.ts'

const OUT = path.join(path.dirname(fileURLToPath(import.meta.url)), 'current')

function seedFolders(seed: { personalDir: string; dir: string }): void {
  localStorage.setItem(
    'wem-folders',
    JSON.stringify({ state: { personalDir: seed.personalDir, dir: seed.dir, recent: [seed.dir] }, version: 0 }),
  )
}

async function waitForSessions(w: Wem, ids: string[]): Promise<void> {
  const deadline = Date.now() + 20_000
  for (;;) {
    const listed = await w.rpc<{ sessions: Array<{ id: string }> }>('sessions.list', {})
    const seen = new Set(listed.sessions.map((item) => item.id))
    if (ids.every((id) => seen.has(id))) return
    if (Date.now() > deadline) throw new Error('会话没有全部进 sessions.list')
    await new Promise((resolve) => setTimeout(resolve, 250))
  }
}

async function screenshotTo(w: Wem, name: string): Promise<void> {
  await w.page.screenshot({ path: path.join(OUT, name) })
}

async function setDark(w: Wem, dark: boolean): Promise<void> {
  await w.page.evaluate((next: boolean) => document.documentElement.classList.toggle('dark', next), dark)
  await w.page.evaluate(
    () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))),
  )
}

async function stripClip(w: Wem): Promise<{ x: number; y: number; width: number; height: number } | null> {
  return await w.page.evaluate(() => {
    const strip = document.querySelector('[role="tablist"]')
    if (!(strip instanceof HTMLElement)) return null
    const rect = strip.getBoundingClientRect()
    return { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) + 120 }
  })
}

const titles = ['整理桌面端视觉原则', '帮我改标签栏的关闭钮', '读一下窗口模型', '工作台文件树对齐', '知识库收录的入口', '把焦点环补上', '深色主题的层级']

await withWem(async (w) => {
  w.page.setDefaultNavigationTimeout(120_000)
  await mkdir(OUT, { recursive: true })
  const space = path.join(w.dataDir, 'space')
  const workbench = w.workspaceDir
  await mkdir(space, { recursive: true })
  await mkdir(path.join(workbench, 'src'), { recursive: true })
  await writeFile(path.join(workbench, 'src', 'paths.ts'), 'export function baseName(p: string): string {\n  return p.split("/").pop() ?? ""\n}\n', 'utf8')

  await w.rpc('workspaces.init', { path: space })
  const ids: string[] = []
  for (const title of titles) {
    const created = await w.rpc<{ session_id: string }>('sessions.create', { folder: space, title })
    await w.rpc('session.send', { session_id: created.session_id, message: title })
    ids.push(created.session_id)
  }
  await waitForSessions(w, ids)

  // 工作台里的知识库，用来把右侧面板打开
  const kbPath = path.join(workbench, 'WemNotes')
  await mkdir(kbPath, { recursive: true })
  const { workspace } = await w.rpc<{ workspace: { id: string } }>('workspaces.init', { path: kbPath })
  await w.rpc('documents.create', { workspace: workspace.id, title: '读书笔记' })
  await w.rpc('documents.create', { workspace: workspace.id, title: '接口备忘' })
  await w.rpc('documents.create', { workspace: workspace.id, title: '周会记录' })

  await w.page.evaluate(seedFolders, { personalDir: space, dir: workbench })
  await w.page.reload({ waitUntil: 'networkidle2' })
  await w.page.waitForFunction(() => document.querySelector('#root')?.childElementCount !== 0, { timeout: 30_000 })
  await new Promise((resolve) => setTimeout(resolve, 1200))

  // 点开 7 条会话，每条开一个标签
  for (let index = 0; index < ids.length; index++) {
    const clicked = await w.page.evaluate((i: number) => {
      const buttons = [...document.querySelectorAll('aside button, div ul li button')].filter(
        (node): node is HTMLButtonElement => node instanceof HTMLButtonElement,
      )
      const row = buttons.find((button) => button.textContent?.includes('') && button.closest('ul li') !== null && (button.textContent ?? '').trim().length > 0)
      const rows = [...document.querySelectorAll('ul li button')].filter(
        (node): node is HTMLButtonElement => node instanceof HTMLButtonElement,
      )
      rows[i]?.click()
      return rows.length
    }, index)
    if (clicked === 0) throw new Error('侧栏里没有会话行')
    await new Promise((resolve) => setTimeout(resolve, 250))
  }
  await w.page.waitForFunction(() => document.querySelectorAll('[role="tab"]').length >= 7, { timeout: 10_000 })
  await new Promise((resolve) => setTimeout(resolve, 500))

  const probe = await w.page.evaluate(() => {
    const strip = document.querySelector('[role="tablist"]')
    const tabs = [...document.querySelectorAll('[role="tab"]')]
    const read = (element: Element | null): string => (element === null ? 'none' : getComputedStyle(element).backgroundColor)
    return {
      strip: read(strip),
      stripClass: strip?.className ?? '',
      tabs: tabs.map((tab) => ({
        text: (tab.querySelector('span.min-w-0')?.textContent ?? '').trim(),
        bg: read(tab),
        color: getComputedStyle(tab).color,
        cls: tab.className,
      })),
      count: tabs.length,
      scrollWidth: strip instanceof HTMLElement ? strip.scrollWidth : 0,
      clientWidth: strip instanceof HTMLElement ? strip.clientWidth : 0,
    }
  })
  console.log('[capture-current] 探针', JSON.stringify(probe, null, 2))

  await setDark(w, false)
  await screenshotTo(w, 'current-tabs-light.png')
  const clipLight = await stripClip(w)
  if (clipLight !== null) await w.page.screenshot({ path: path.join(OUT, 'current-tabstrip-light.png'), clip: clipLight })

  await setDark(w, true)
  await screenshotTo(w, 'current-tabs-dark.png')
  const clipDark = await stripClip(w)
  if (clipDark !== null) await w.page.screenshot({ path: path.join(OUT, 'current-tabstrip-dark.png'), clip: clipDark })
})
