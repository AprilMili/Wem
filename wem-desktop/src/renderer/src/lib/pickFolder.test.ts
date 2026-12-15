/**
 * 「打开文件夹」这条链路的规则（node --test 跑，依赖全用假的）
 *
 * 这类函数最容易出的错是静默失败：对话框抛错、打开不起来，界面却什么都不说。
 * 这里钉住三件事：取消不算失败、选中了就打开、任何失败都必须 report。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { pickAndOpenFolder } from './pickFolder.ts'

function harness(overrides: {
  pickPath?: () => Promise<string | null>
  open?: (dir: string) => Promise<void>
} = {}) {
  const calls: string[] = []
  const reports: string[] = []
  const deps = {
    pickPath: overrides.pickPath ?? (async () => '/work/proj'),
    open: overrides.open ?? (async (dir: string) => { calls.push(`open:${dir}`) }),
    report: (message: string) => { reports.push(message) },
  }
  return { deps, calls, reports }
}

test('选中文件夹：打开成工作台（上下文、会话、知识库都在 open 里一起换）', async () => {
  const { deps, calls, reports } = harness()
  assert.equal(await pickAndOpenFolder(deps), 'picked')
  assert.deepEqual(calls, ['open:/work/proj'])
  assert.deepEqual(reports, [])
})

test('用户取消：不算失败，也不去开任何东西', async () => {
  const { deps, calls, reports } = harness({ pickPath: async () => null })
  assert.equal(await pickAndOpenFolder(deps), 'cancelled')
  assert.deepEqual(calls, [])
  assert.deepEqual(reports, [])
})

test('对话框本身打不开：报出来，不静默', async () => {
  const { deps, calls, reports } = harness({
    pickPath: async () => {
      throw new Error('只在桌面端可用')
    },
  })
  assert.equal(await pickAndOpenFolder(deps), 'failed')
  assert.deepEqual(calls, [])
  assert.equal(reports.length, 1)
  assert.match(reports[0] ?? '', /只在桌面端可用/)
})

test('打不开：报出来并算失败', async () => {
  const { deps, calls, reports } = harness({
    open: async () => {
      throw new Error('工作空间开不了')
    },
  })
  assert.equal(await pickAndOpenFolder(deps), 'failed')
  assert.deepEqual(calls, [])
  assert.equal(reports.length, 1)
  assert.match(reports[0] ?? '', /\/work\/proj.*工作空间开不了/)
})
