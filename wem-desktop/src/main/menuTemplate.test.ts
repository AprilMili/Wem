/**
 * 菜单模板（node --test 跑；Electron 只以类型出现）
 *
 * 三件事：每个条目接到哪个动作、窗口菜单在最大化时改口、没有应用菜单的平台上主进程接哪几组键。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { appMenuTemplate, pcMenuShortcut, windowMenuTemplate } from './menuTemplate.ts'
import type { MenuHandlers } from './menuTemplate.ts'

type Item = { label?: string; accelerator?: string; submenu?: Item[]; click?: unknown }

/** 记下每次调用；每条断言就是一条「谁被调了」 */
function recordingHandlers(log: string[]): MenuHandlers {
  return {
    sendAction: (action) => log.push(`action:${action}`),
    minimize: () => log.push('minimize'),
    toggleMaximize: () => log.push('toggleMaximize'),
    close: () => log.push('close'),
    reload: () => log.push('reload'),
    toggleDevTools: () => log.push('devtools'),
    toggleFullScreen: () => log.push('fullscreen'),
    openLogDir: () => log.push('log'),
  }
}

function flatten(items: Item[]): Item[] {
  return items.flatMap((item) => [item, ...(item.submenu === undefined ? [] : flatten(item.submenu))])
}

function byLabel(items: Item[]): Record<string, Item> {
  return Object.fromEntries(items.map((item) => [item.label, item]))
}

function click(item: Item | undefined): void {
  ;(item?.click as (() => void) | undefined)?.()
}

test('汉堡菜单：界面才能做的三个动作按名字推给界面，快捷键与界面侧接的是同一组', () => {
  const log: string[] = []
  const items = byLabel(flatten(appMenuTemplate(recordingHandlers(log), false) as Item[]))
  click(items['新建对话'])
  click(items['打开文件夹…'])
  click(items['设置'])
  assert.deepEqual(log, ['action:session.new', 'action:folder.open', 'action:settings.open'])
  assert.equal(items['新建对话']?.accelerator, 'CmdOrCtrl+N')
  assert.equal(items['设置']?.accelerator, 'CmdOrCtrl+,')
})

test('汉堡菜单：查看与帮助里的主进程动作各接各的', () => {
  const log: string[] = []
  const items = byLabel(flatten(appMenuTemplate(recordingHandlers(log), false) as Item[]))
  click(items['重新加载'])
  click(items['切换开发者工具'])
  click(items['切换全屏'])
  click(items['打开日志目录'])
  assert.deepEqual(log, ['reload', 'devtools', 'fullscreen', 'log'])
})

test('窗口菜单：三个按钮各接各的，最大化时那一条改口成「还原」', { skip: process.platform === 'darwin' }, () => {
  const log: string[] = []
  const normal = byLabel(windowMenuTemplate(recordingHandlers(log), false) as Item[])
  click(normal['最小化'])
  click(normal['最大化'])
  click(normal['关闭'])
  assert.deepEqual(log, ['minimize', 'toggleMaximize', 'close'])

  const maximizedLog: string[] = []
  const maximized = byLabel(windowMenuTemplate(recordingHandlers(maximizedLog), true) as Item[])
  assert.equal(maximized['最大化'], undefined, '最大化时不该再有「最大化」')
  click(maximized['还原'])
  assert.deepEqual(maximizedLog, ['toggleMaximize'])
})

test('pcMenuShortcut：只认 Ctrl+R、Ctrl+Shift+R、Ctrl+Shift+I、F12、F11，别的组合不碰', () => {
  const press = (code: string, modifiers: Partial<{ control: boolean; shift: boolean; alt: boolean; meta: boolean }> = {}) =>
    pcMenuShortcut({ type: 'keyDown', code, control: false, alt: false, shift: false, meta: false, ...modifiers })
  assert.equal(press('KeyR', { control: true }), 'reload')
  assert.equal(press('KeyR', { control: true, shift: true }), 'forceReload')
  assert.equal(press('KeyI', { control: true, shift: true }), 'toggleDevTools')
  assert.equal(press('KeyI', { control: true }), null)
  assert.equal(press('F12'), 'toggleDevTools')
  assert.equal(press('F11'), 'toggleFullScreen')
  // Cmd+R 是 macOS 应用菜单的事，新建对话归界面：主进程都不碰
  assert.equal(press('KeyR', { meta: true }), null)
  assert.equal(press('KeyN', { control: true }), null)
  assert.equal(press('KeyR', { control: true, alt: true }), null)
})