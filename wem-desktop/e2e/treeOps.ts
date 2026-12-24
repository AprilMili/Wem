/**
 * 两棵树的写操作与键盘 e2e：node e2e/treeOps.ts
 *
 * 文件树：新建文件夹 → 新建文件 → F2 改名 → 右键删除（确认写明进回收站）；
 * 另一窗口（同一 daemon 的另一条 WS 连接）靠 fs.changed 跟着刷新改名与删除；
 * 键盘 ↓→Enter 打开文件、输入字母类型查找跳到下一项；长文件名保扩展名、按类型图标齐全。
 * 文档树：右键文档行 → 新建文档 → 就地输入标题提交。
 */

import assert from 'node:assert/strict'
import { access, mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import type { Page } from 'puppeteer-core'
import { withWem } from './harness.ts'
import { WAIT_MS, reloadPage } from './editor.ts'

const FILE_TREE = '[data-section="file-tree"]'
const KNOWLEDGE_SECTION = '[data-section="workspace-knowledge"]'
const DIALOG = '[data-slot="dialog-content"]'
const LONG_NAME = 'a-very-long-report-file-name-used-to-check-extension-preservation.md'

interface Match {
  text?: string
  textIncludes?: string
  name?: string
  title?: string
  inside?: string
}

async function clickButton(page: Page, match: Match): Promise<void> {
  await page.evaluate((m: Match) => {
    const root = m.inside === undefined ? document : document.querySelector(m.inside)
    if (root === null) throw new Error(`容器 ${String(m.inside)} 不在页面上`)
    const hit = [...root.querySelectorAll<HTMLButtonElement>('button')].find((b) => {
      if (b.getClientRects().length === 0) return false
      const text = (b.textContent ?? '').trim()
      const name = (b.getAttribute('aria-label') ?? text).trim()
      const title = b.getAttribute('title') ?? ''
      if (m.text !== undefined && text !== m.text) return false
      if (m.textIncludes !== undefined && !text.includes(m.textIncludes)) return false
      if (m.name !== undefined && name !== m.name) return false
      if (m.title !== undefined && title !== m.title) return false
      return true
    })
    if (hit === undefined) {
      const visible = [...root.querySelectorAll<HTMLButtonElement>('button')]
        .filter((b) => b.getClientRects().length > 0)
        .map((b) => `${(b.textContent ?? '').trim() || b.getAttribute('aria-label') || ''}|${b.title}`)
      throw new Error(`找不到按钮 ${JSON.stringify(m)}；画面上的按钮：${visible.slice(0, 40).join(' ; ')}`)
    }
    hit.focus()
    hit.click()
  }, match)
}

async function rowOf(page: Page, selector: string, name: string): Promise<boolean> {
  return page.evaluate(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      return rows.some(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
    },
    selector,
    name,
  )
}

async function waitTreeRow(page: Page, selector: string, name: string, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      return rows.some(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
    },
    { timeout },
    selector,
    name,
  )
}

async function waitTreeRowGone(page: Page, selector: string, name: string, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      return !rows.some(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
    },
    { timeout },
    selector,
    name,
  )
}

async function clickTreeRow(page: Page, selector: string, name: string): Promise<void> {
  await page.evaluate(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      const hit = rows.find(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
      if (hit === undefined) throw new Error(`树 ${sel} 里找不到行 ${JSON.stringify(target)}`)
      hit.click()
    },
    selector,
    name,
  )
}

async function rightClickTreeRow(page: Page, selector: string, name: string): Promise<void> {
  await page.evaluate(
    (sel, target) => {
      const root = document.querySelector(sel)
      const rows = [...(root?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])]
      const hit = rows.find(
        (row) => (row.textContent ?? '').trim() === target && row.getClientRects().length > 0,
      )
      if (hit === undefined) throw new Error(`树 ${sel} 里找不到可右击的行 ${JSON.stringify(target)}`)
      const rect = hit.getBoundingClientRect()
      hit.dispatchEvent(
        new MouseEvent('contextmenu', {
          bubbles: true,
          cancelable: true,
          button: 2,
          clientX: rect.left + 24,
          clientY: rect.top + rect.height / 2,
        }),
      )
    },
    selector,
    name,
  )
  await page.waitForFunction(() => document.querySelector('[role="menuitem"]') !== null, {
    timeout: WAIT_MS,
  })
}

async function menuLabels(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map((item) =>
      (item.textContent ?? '').trim(),
    ),
  )
}

async function clickMenuItem(page: Page, label: string): Promise<void> {
  await page.evaluate((target) => {
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((element) =>
      (element.textContent ?? '').includes(target),
    )
    if (item === undefined) throw new Error(`菜单里找不到 ${target}`)
    item.click()
  }, label)
  await page.waitForFunction(() => document.querySelector('[role="menuitem"]') === null, {
    timeout: WAIT_MS,
  })
}

/** 合成 HTML5 拖拽：dragstart 带上真 DataTransfer，dragover / drop 打到目标行（文件树拖动移动的处理器读的就是它） */
async function dragRowTo(page: Page, selector: string, sourceName: string, targetName: string): Promise<void> {
  await page.evaluate(
    (sel, source, target) => {
      const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)]
      const find = (name: string): HTMLElement => {
        const row = rows.find((item) => (item.textContent ?? '').trim() === name)
        if (row === undefined) throw new Error(`拖动找不到行：${name}（可见行：${rows.map((r) => (r.textContent ?? '').trim()).join(' | ')}）`)
        return row
      }
      const transfer = new DataTransfer()
      const event = (type: string, element: HTMLElement): void => {
        element.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer }))
      }
      event('dragstart', find(source))
      event('dragover', find(target))
      event('drop', find(target))
      event('dragend', find(source))
    },
    selector,
    sourceName,
    targetName,
  )
}

async function waitDialog(page: Page, present: boolean, timeout = WAIT_MS): Promise<void> {
  await page.waitForFunction(
    (want: boolean) => (document.querySelector('[data-slot="dialog-content"]') !== null) === want,
    { timeout },
    present,
  )
}

async function replaceInput(page: Page, selector: string, value: string): Promise<void> {
  await page.focus(selector)
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyA')
  await page.keyboard.up('Control')
  await page.keyboard.press('Backspace')
  if (value !== '') await page.keyboard.type(value)
}

/** 弹层（右键菜单 / 对话框）的进场动画没落定就截图会拍到半透明：等它画完 */
async function settle(ms = 300): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms))
}

async function waitEditorTab(page: Page, title: string): Promise<void> {
  await page.waitForFunction(
    (needle) => {
      const active = document.querySelector('[role="tab"][aria-selected="true"]')
      return (active?.textContent ?? '').includes(needle)
    },
    { timeout: 30_000 },
    title,
  )
}

await withWem(async (w) => {
  const space = path.join(w.dataDir, 'space')
  const workbench = w.workspaceDir
  await mkdir(space, { recursive: true })
  await mkdir(workbench, { recursive: true })
  await Promise.all([
    writeFile(path.join(workbench, 'alpha.ts'), 'export const alpha = 1\n', 'utf8'),
    writeFile(path.join(workbench, 'beta.md'), '# beta\n', 'utf8'),
    writeFile(path.join(workbench, 'notes.txt'), 'notes\n', 'utf8'),
    writeFile(path.join(workbench, 'config.json'), '{"ok":true}\n', 'utf8'),
    writeFile(path.join(workbench, 'bundle.zip'), 'zip\n', 'utf8'),
    writeFile(path.join(workbench, 'deploy.sh'), 'echo ok\n', 'utf8'),
    writeFile(path.join(workbench, 'mystery.xyz'), '?\n', 'utf8'),
    writeFile(path.join(workbench, '笔记.wemd'), '{"version":1}\n', 'utf8'),
    writeFile(path.join(workbench, LONG_NAME), 'long\n', 'utf8'),
    writeFile(
      path.join(workbench, 'logo.png'),
      Buffer.from(
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
        'base64',
      ),
    ),
  ])
  const notesRoot = path.join(workbench, 'WemNotes')
  await mkdir(notesRoot, { recursive: true })
  const { workspace: notesBase } = await w.rpc<{ workspace: { id: string; root: string; name: string } }>(
    'workspaces.init',
    { path: notesRoot },
  )
  await w.rpc('documents.create', { workspace: notesBase.id, title: '初始文档' })

  await w.page.evaluate(
    (value) =>
      localStorage.setItem('wem-folders', JSON.stringify({ state: value, version: 0 })),
    { personalDir: space, dir: workbench, recent: [workbench] },
  )
  await reloadPage(w.page)
  await clickButton(w.page, { title: '工作台' })
  await waitTreeRow(w.page, FILE_TREE, 'alpha.ts')

  // 图标覆盖各类型；.wemd 与普通文本同用笔记图标
  const iconInfo = await w.page.evaluate((sel) => {
    const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)]
    const byName: Record<string, string> = {}
    for (const row of rows) {
      const name = (row.textContent ?? '').trim()
      const svg = row.querySelector('svg')
      byName[name] = svg?.innerHTML ?? ''
    }
    const names = [
      'alpha.ts',
      'beta.md',
      'config.json',
      'logo.png',
      'bundle.zip',
      'deploy.sh',
      '笔记.wemd',
      'mystery.xyz',
    ]
    return {
      missing: names.filter((name) => (byName[name] ?? '') === ''),
      distinct: new Set(names.map((name) => byName[name])).size,
      wemdSameAsText: byName['笔记.wemd'] === byName['beta.md'],
      codeDiffersFromText: byName['alpha.ts'] !== byName['beta.md'],
    }
  }, FILE_TREE)
  assert.deepEqual(iconInfo.missing, [], '各类型文件都应在文件树里画出图标')
  assert.ok(iconInfo.distinct >= 6, `七类图标至少应能区分出六种，实际 ${iconInfo.distinct}`)
  assert.equal(iconInfo.wemdSameAsText, true, '.wemd 与文本/配置共用笔记图标')
  assert.equal(iconInfo.codeDiffersFromText, true, '代码文件与文本文件图标应不同')

  const truncation = await w.page.evaluate(
    (sel, target) => {
      const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)]
      const row = rows.find((item) => (item.textContent ?? '').trim() === target)
      const nameSpan = row?.querySelector<HTMLElement>('span.ml-1')
      const stem = nameSpan?.firstElementChild as HTMLElement | null | undefined
      const ext = nameSpan?.lastElementChild as HTMLElement | null | undefined
      if (row === undefined || nameSpan === null || nameSpan === undefined || stem == null || ext == null) {
        return null
      }
      const style = getComputedStyle(stem)
      const rowWidth = row.getBoundingClientRect().width
      const extBox = ext.getBoundingClientRect()
      return {
        stemText: stem.textContent ?? '',
        extText: ext.textContent ?? '',
        extWidth: extBox.width,
        stemOverflow: style.overflow,
        stemTextOverflow: style.textOverflow,
        stemClipped: stem.scrollWidth > stem.clientWidth,
        rowWidth,
      }
    },
    FILE_TREE,
    LONG_NAME,
  )
  assert.ok(truncation !== null, '长文件名行应存在')
  assert.equal(truncation.extText, '.md', '扩展名保持完整')
  assert.ok(truncation.extWidth > 0, '扩展名应有自己的一小段宽度')
  assert.equal(truncation.stemOverflow, 'hidden', '词干应截断')
  assert.equal(truncation.stemTextOverflow, 'ellipsis', '词干用省略号截断')
  assert.equal(truncation.stemClipped, true, '长名字的词干应被裁掉一部分')

  // 选中 + 悬停 + 键盘焦点三态截图：先点 alpha.ts，再用 ↓ 移到下一项（键盘焦点环）
  await clickTreeRow(w.page, FILE_TREE, 'alpha.ts')
  await waitEditorTab(w.page, 'alpha.ts')
  await w.page.keyboard.press('ArrowDown')
  const focusedAfterDown = await w.page.evaluate(() => {
    const active = document.activeElement as HTMLElement | null
    return active?.getAttribute('role') === 'treeitem' ? (active.textContent ?? '').trim() : null
  })
  assert.equal(focusedAfterDown, 'beta.md', '↓ 应把焦点移到下一行 beta.md')
  const betaBox = await w.page.evaluate((sel) => {
    const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)]
    const row = rows.find((item) => (item.textContent ?? '').trim() === 'beta.md')
    const rect = row?.getBoundingClientRect()
    return rect === undefined ? null : { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
  }, FILE_TREE)
  assert.ok(betaBox !== null)
  await w.page.mouse.move(betaBox.x, betaBox.y)
  await new Promise((resolve) => setTimeout(resolve, 150))
  console.log(`[treeOps] 三态与图标/长名截断截图 ${await w.shot('tree-file-tree-states')}`)

  // ↓ 已到 beta.md；Enter 打开它（Monaco）
  await w.page.keyboard.press('Enter')
  await waitEditorTab(w.page, 'beta.md')
  await w.page.waitForFunction(() => document.querySelector('.monaco-editor .view-lines') !== null, {
    timeout: 30_000,
  })
  console.log('[treeOps] 文件树  ↓→Enter 打开 beta.md')

  // 类型查找：点 alpha.ts 后输入 notes，应跳到 notes.txt
  await clickTreeRow(w.page, FILE_TREE, 'alpha.ts')
  await waitEditorTab(w.page, 'alpha.ts')
  await w.page.keyboard.type('notes')
  const focusedByTypeahead = await w.page.evaluate(() => {
    const active = document.activeElement as HTMLElement | null
    return active?.getAttribute('role') === 'treeitem' ? (active.textContent ?? '').trim() : null
  })
  assert.equal(focusedByTypeahead, 'notes.txt', '输入字母做类型查找应跳到 notes.txt')
  console.log(`[treeOps] 文件树  类型查找 notes → notes.txt  ${await w.shot('tree-typeahead')}`)

  // 头部：新建文件夹（就地一行）→ 新建文件
  await clickButton(w.page, { name: '新建文件夹', inside: FILE_TREE })
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[data-tree-edit]`) !== null,
    { timeout: WAIT_MS },
    FILE_TREE,
  )
  console.log(`[treeOps] 就地新建文件夹截图 ${await w.shot('tree-inline-new-folder')}`)
  await replaceInput(w.page, `${FILE_TREE} input[data-tree-edit]`, '归档')
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, FILE_TREE, '归档')
  assert.equal(await rowOf(w.page, FILE_TREE, 'alpha.ts'), true)

  await clickButton(w.page, { name: '新建文件', inside: FILE_TREE })
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[data-tree-edit]`) !== null,
    { timeout: WAIT_MS },
    FILE_TREE,
  )
  await replaceInput(w.page, `${FILE_TREE} input[data-tree-edit]`, '新文件.txt')
  console.log(`[treeOps] 就地新建文件截图 ${await w.shot('tree-inline-new-file')}`)
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, FILE_TREE, '新文件.txt')
  assert.equal(await access(path.join(workbench, '新文件.txt')).then(() => true).catch(() => false), true)
  console.log('[treeOps] 文件树  新建文件夹 归档、新建文件 新文件.txt')

  // 第二窗口：同一 daemon 的另一条 WS 连接，后面验 fs.changed 刷新
  const page2 = await w.page.browserContext().newPage()
  await page2.setViewport({ width: 1440, height: 900 })
  await page2.goto(w.origin, { waitUntil: 'load' })
  await page2.waitForFunction(() => (document.getElementById('root')?.childElementCount ?? 0) > 0, {
    timeout: WAIT_MS,
  })
  await clickButton(page2, { title: '工作台' })
  await waitTreeRow(page2, FILE_TREE, '新文件.txt')

  // 第二个窗口把这一页挤成后台页，后台页不跑 rAF 也不跑动画（菜单关不上、焦点还不回去，
  // 等待也干等）：驱动谁就把谁带到前台，轮到等另一个窗口时再换
  await w.page.bringToFront()
  // F2 就地改名：保扩展名；两窗口都刷新
  await clickTreeRow(w.page, FILE_TREE, '新文件.txt')
  await w.page.keyboard.press('F2')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[data-tree-edit]`) !== null,
    { timeout: WAIT_MS },
    FILE_TREE,
  )
  const renameValue = await w.page.evaluate(
    (sel) => (document.querySelector(`${sel} input[data-tree-edit]`) as HTMLInputElement | null)?.value ?? '',
    FILE_TREE,
  )
  assert.equal(renameValue, '新文件.txt', 'F2 应把该行切成带当前名字的输入框')
  await replaceInput(w.page, `${FILE_TREE} input[data-tree-edit]`, '改名后.md')
  console.log(`[treeOps] 就地重命名截图 ${await w.shot('tree-inline-rename')}`)
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, FILE_TREE, '改名后.md')
  await waitTreeRowGone(w.page, FILE_TREE, '新文件.txt')
  await page2.bringToFront()
  await waitTreeRow(page2, FILE_TREE, '改名后.md')
  await waitTreeRowGone(page2, FILE_TREE, '新文件.txt')
  await w.page.bringToFront()
  console.log('[treeOps] 文件树  F2 改名 新文件.txt → 改名后.md；另一窗口收到 fs.changed 刷新')

  // 右键菜单：项齐全；Esc 关闭并把焦点还到行上
  await rightClickTreeRow(w.page, FILE_TREE, '改名后.md')
  const fileMenu = await menuLabels(w.page)
  for (const expected of ['新建文件', '新建文件夹', '重命名', '删除', '复制路径', '复制相对路径']) {
    assert.ok(
      fileMenu.some((label) => label.includes(expected)),
      `文件树右键菜单缺少「${expected}」：${fileMenu.join(' | ')}`,
    )
  }
  await settle()
  console.log(`[treeOps] 文件树右键菜单截图 ${await w.shot('tree-file-tree-context-menu')}`)
  await w.page.keyboard.press('Escape')
  await w.page.waitForFunction(
    () => !document.querySelector('[role="menuitem"]'),
    { timeout: WAIT_MS },
  )
  await w.page.waitForFunction(
    (sel) =>
      document.activeElement !== null &&
      document.activeElement.getAttribute('role') === 'treeitem' &&
      (document.activeElement.textContent ?? '').trim() === '改名后.md' &&
      document.querySelector(sel)?.contains(document.activeElement) === true,
    { timeout: WAIT_MS },
    FILE_TREE,
  )

  // 右键删除：确认框写明进回收站；另一窗口跟着移除
  await rightClickTreeRow(w.page, FILE_TREE, '改名后.md')
  await clickMenuItem(w.page, '删除')
  await waitDialog(w.page, true)
  const dialogText = await w.page.evaluate(
    (sel) => document.querySelector(sel)?.textContent ?? '',
    DIALOG,
  )
  assert.match(dialogText, /回收站/, '删除确认框必须写明进回收站')
  assert.match(dialogText, /改名后\.md/, '确认框要点名被删的文件')
  await settle()
  console.log(`[treeOps] 删除确认截图 ${await w.shot('tree-delete-confirm')}`)
  await clickButton(w.page, { text: '移进回收站', inside: DIALOG })
  await waitDialog(w.page, false)
  await waitTreeRowGone(w.page, FILE_TREE, '改名后.md')
  await page2.bringToFront()
  await waitTreeRowGone(page2, FILE_TREE, '改名后.md')
  await w.page.bringToFront()
  assert.equal(
    await access(path.join(workbench, '改名后.md')).then(() => true).catch(() => false),
    false,
    '删除后磁盘上不应再有这个文件',
  )
  console.log('[treeOps] 文件树  右键删除（确认进回收站）；另一窗口跟着消失')
  await page2.close()

  // 拖动移动：notes.txt 拖到「归档」= fs.rename 移入；根里消失、磁盘换位置、展开能看到
  await dragRowTo(w.page, FILE_TREE, 'notes.txt', '归档')
  await waitTreeRowGone(w.page, FILE_TREE, 'notes.txt')
  assert.equal(
    await access(path.join(workbench, 'notes.txt')).then(() => true).catch(() => false),
    false,
    '拖动后原位置不应再有 notes.txt',
  )
  assert.equal(
    await access(path.join(workbench, '归档', 'notes.txt')).then(() => true).catch(() => false),
    true,
    '拖动后 notes.txt 应在 归档 里',
  )
  await clickTreeRow(w.page, FILE_TREE, '归档')
  await waitTreeRow(w.page, FILE_TREE, 'notes.txt')
  console.log(`[treeOps] 文件树  拖动 notes.txt → 归档（fs.rename 移入）；截图 ${await w.shot('tree-drag-move')}`)

  // 文档树：右键文档行 → 新建文档 → 就地输入标题提交
  await waitTreeRow(w.page, KNOWLEDGE_SECTION, '初始文档')
  await rightClickTreeRow(w.page, KNOWLEDGE_SECTION, '初始文档')
  const docMenu = await menuLabels(w.page)
  for (const expected of ['新建文档', '新建文件夹', '重命名', '删除', '复制链接']) {
    assert.ok(
      docMenu.some((label) => label.includes(expected)),
      `文档树右键菜单缺少「${expected}」：${docMenu.join(' | ')}`,
    )
  }
  await settle()
  console.log(`[treeOps] 文档树右键菜单截图 ${await w.shot('tree-doc-tree-context-menu')}`)
  await clickMenuItem(w.page, '新建文档')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="新建文档标题"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await w.shot('tree-doc-tree-inline-new')
  await replaceInput(
    w.page,
    `${KNOWLEDGE_SECTION} input[aria-label="新建文档标题"]`,
    '右键新建',
  )
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, KNOWLEDGE_SECTION, '右键新建')
  const listed = await w.rpc<{ documents: { title: string; folder: string }[] }>('documents.list', {
    workspace: notesBase.id,
  })
  assert.equal(
    listed.documents.some((doc) => doc.title === '右键新建' && doc.folder === ''),
    true,
    '右键新建的文档应建在当前文件夹（根）',
  )
  // 文档 F2 改名 → 右键删除（确认框写明进回收站）
  await clickTreeRow(w.page, KNOWLEDGE_SECTION, '右键新建')
  await w.page.keyboard.press('F2')
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="重命名 右键新建"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[data-tree-edit]`, '右键改名')
  console.log(`[treeOps] 文档树就地重命名截图 ${await w.shot('tree-doc-tree-inline-rename')}`)
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, KNOWLEDGE_SECTION, '右键改名')
  await waitTreeRowGone(w.page, KNOWLEDGE_SECTION, '右键新建')
  await rightClickTreeRow(w.page, KNOWLEDGE_SECTION, '右键改名')
  await clickMenuItem(w.page, '删除')
  await waitDialog(w.page, true)
  const docDialogText = await w.page.evaluate(
    (sel) => document.querySelector(sel)?.textContent ?? '',
    DIALOG,
  )
  assert.match(docDialogText, /回收站/, '文档删除确认框必须写明进回收站')
  await settle()
  console.log(`[treeOps] 文档删除确认截图 ${await w.shot('tree-doc-delete-confirm')}`)
  await clickButton(w.page, { text: '移进回收站', inside: DIALOG })
  await waitDialog(w.page, false)
  await waitTreeRowGone(w.page, KNOWLEDGE_SECTION, '右键改名')
  // 文档树文件夹行：悬停两钮与右键并存
  await clickButton(w.page, { name: '新建文件夹', inside: KNOWLEDGE_SECTION })
  await w.page.waitForFunction(
    (sel) => document.querySelector(`${sel} input[aria-label="新建文件夹名"]`) !== null,
    { timeout: WAIT_MS },
    KNOWLEDGE_SECTION,
  )
  await replaceInput(w.page, `${KNOWLEDGE_SECTION} input[data-tree-edit]`, '归档夹')
  await w.page.keyboard.press('Enter')
  await waitTreeRow(w.page, KNOWLEDGE_SECTION, '归档夹')
  const folderHover = await w.page.evaluate((sel) => {
    const rows = [...document.querySelectorAll<HTMLElement>(`${sel} [role="treeitem"]`)]
    const row = rows.find((item) => (item.textContent ?? '').trim() === '归档夹')
    if (row === undefined) return null
    const rect = row.getBoundingClientRect()
    return {
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
      actions: [...row.querySelectorAll<HTMLButtonElement>('button')].map(
        (button) => button.getAttribute('aria-label') ?? '',
      ),
    }
  }, KNOWLEDGE_SECTION)
  assert.ok(folderHover !== null, '新建的文档文件夹行应可见')
  assert.ok(
    folderHover.actions.includes('在「归档夹」下新建文档'),
    `文件夹行应有悬停「新建文档」钮：${folderHover.actions.join(' | ')}`,
  )
  assert.ok(
    folderHover.actions.includes('删除文件夹「归档夹」'),
    `文件夹行应有悬停「删除」钮：${folderHover.actions.join(' | ')}`,
  )
  await w.page.mouse.move(folderHover.x, folderHover.y)
  await settle()
  console.log(`[treeOps] 文档树文件夹悬停两钮截图 ${await w.shot('tree-doc-tree-folder-hover')}`)
  console.log(`[treeOps] 文档树右键新建文档截图 ${await w.shot('tree-doc-tree')}`)
  console.log('[treeOps] 全部通过')
})