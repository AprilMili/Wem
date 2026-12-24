/**
 * 用户设置读写（node --test 跑，假 wsClient 替身）
 *
 * 钉住：settings.set 是整份替换，客户端只换 editor 子树，settings.json 里别的顶层键原样带着；
 * 没读到过 daemon 上那份之前不回写（不知道文件里还有什么）。
 * 每条用例自己重置（resetForTest）：单跑、换序都一样。
 */

import assert from 'node:assert/strict'
import { beforeEach, test } from 'node:test'
import { callsOf, fireOpen, flush, port, resetPort } from '../../test/storeHarness.ts'

const { useSettingsStore } = await import('@/stores/settingsStore.ts')

beforeEach(() => {
  useSettingsStore.getState().resetForTest()
})

test('settings.get 失败过（没读到原文）：本地改了也不回写整份，免得盖掉文件里别的键', async () => {
  resetPort()
  port.rpc = async (method) => {
    if (method === 'settings.get') throw new Error('daemon 没连上')
    throw new Error(`不该发出去的 rpc: ${method}`)
  }

  await useSettingsStore.getState().loadRemote()
  useSettingsStore.getState().updateEditor('codeBlockWrap', true)
  await flush()

  assert.deepEqual(callsOf('settings.set'), [])
  assert.equal(useSettingsStore.getState().settings.editor.codeBlockWrap, true)
})

test('loadRemote 后 updateEditor：只换 editor 子树，其余顶层键（theme 等）原样带着发回去', async () => {
  resetPort()
  const saved: unknown[] = []
  port.rpc = async (method, params) => {
    if (method === 'settings.get') {
      return { editor: { headingNumbering: false, codeBlockWrap: false }, theme: 'dark', font_size: 15 }
    }
    if (method === 'settings.set') {
      saved.push((params as { settings: unknown }).settings)
      return null
    }
    throw new Error(`没配的 rpc: ${method}`)
  }

  await useSettingsStore.getState().loadRemote()
  useSettingsStore.getState().updateEditor('headingNumbering', true)
  await flush()

  assert.deepEqual(saved, [
    {
      editor: { headingNumbering: true, codeBlockWrap: false },
      theme: 'dark',
      font_size: 15,
    },
  ])
  assert.deepEqual(useSettingsStore.getState().settings.editor, { headingNumbering: true, codeBlockWrap: false })
  // resetEditor 同样保留别的键
  useSettingsStore.getState().resetEditor()
  await flush()
  assert.deepEqual(saved[1], {
    editor: { headingNumbering: false, codeBlockWrap: false },
    theme: 'dark',
    font_size: 15,
  })
})

test('updateEditor 回写失败：错误留在 saveError 里给人看，下一次成功就清掉', async () => {
  resetPort()
  let fail = true
  port.rpc = async (method) => {
    if (method === 'settings.get') return { editor: { headingNumbering: false, codeBlockWrap: false } }
    if (method === 'settings.set') {
      if (fail) throw new Error('daemon 拒了这次写入')
      return null
    }
    throw new Error(`没配的 rpc: ${method}`)
  }

  await useSettingsStore.getState().loadRemote()
  useSettingsStore.getState().updateEditor('codeBlockWrap', true)
  await flush()
  assert.match(useSettingsStore.getState().saveError ?? '', /daemon 拒了这次写入/)
  // 本地仍显示用户要的值：失败是「没存上」，不是把开关弹回来
  assert.equal(useSettingsStore.getState().settings.editor.codeBlockWrap, true)

  fail = false
  useSettingsStore.getState().updateEditor('codeBlockWrap', false)
  await flush()
  assert.equal(useSettingsStore.getState().saveError, null)
})

test('启动时 WS 没连上不算读失败：不显示错误，连上后 onOpen 自动补读；没读到原文时的本地改动明说不会回写', async () => {
  resetPort()
  let connected = false
  port.rpc = async (method) => {
    if (method === 'settings.get') {
      if (!connected) throw new Error('WS 未连接')
      return { editor: { headingNumbering: false, codeBlockWrap: false } }
    }
    if (method === 'settings.set') return null
    throw new Error(`没配的 rpc: ${method}`)
  }

  await useSettingsStore.getState().loadRemote()
  assert.equal(useSettingsStore.getState().loadError, null)
  assert.equal(useSettingsStore.getState().remoteRaw, null)
  useSettingsStore.getState().updateEditor('headingNumbering', true)
  assert.match(useSettingsStore.getState().saveError ?? '', /不会保存|不会回写/)

  connected = true
  fireOpen()
  await flush()
  assert.equal(useSettingsStore.getState().loadError, null)
  assert.notEqual(useSettingsStore.getState().remoteRaw, null)
  assert.equal(useSettingsStore.getState().saveError, null)
})

test('settings.get 真正失败（已连上但报错）：loadError 记着原因，下一次读成功清掉', async () => {
  resetPort()
  let fail = true
  port.rpc = async (method) => {
    if (method === 'settings.get') {
      if (fail) throw new Error('daemon 挂了')
      return { editor: { headingNumbering: false, codeBlockWrap: false } }
    }
    if (method === 'settings.set') return null
    throw new Error(`没配的 rpc: ${method}`)
  }

  await useSettingsStore.getState().loadRemote()
  assert.match(useSettingsStore.getState().loadError ?? '', /读取设置失败：daemon 挂了/)
  useSettingsStore.getState().updateEditor('headingNumbering', true)
  assert.match(useSettingsStore.getState().saveError ?? '', /不会保存|不会回写/)

  fail = false
  await useSettingsStore.getState().loadRemote()
  assert.equal(useSettingsStore.getState().loadError, null)
  assert.equal(useSettingsStore.getState().saveError, null)
})