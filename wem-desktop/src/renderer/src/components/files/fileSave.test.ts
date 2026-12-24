/**
 * 文件保存的只读闸（node --test 跑，假 wsClient 替身）
 *
 * 钉住：截断文件（editLimit 不认可编辑）即使 Ctrl+S 走到保存，也不许发出 fs.write ——
 * 拿到的只是前一段，写回去就把磁盘文件截断了。同时验证按钮路径正常能存。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { callsOf, flush, port, resetPort } from '../../../test/storeHarness.ts'

const { saveFile } = await import('@/components/files/fileSave.ts')
const { editLimit } = await import('@/components/files/fileEditPolicy.ts')
const { useFileEditorStore } = await import('@/stores/fileEditorStore.ts')

const FOLDER = 'L:\\work'
const PATH = 'L:\\work\\big.txt'

function sessionWith(content: string, version: string) {
  useFileEditorStore.getState().loaded(PATH, { content, version })
  useFileEditorStore.getState().edit(PATH, '改过')
  return version
}

test('截断文件：editLimit 判不可编辑，saveFile 直接拦住，不发 fs.write（Ctrl+S 不会截断磁盘文件）', async () => {
  resetPort()
  port.rpc = async (method) => {
    if (method === 'fs.write') return { version: 'v-next', conflict: null }
    throw new Error(`不该发的 rpc: ${method}`)
  }
  const limit = editLimit({
    is_binary: false,
    truncated: true,
    size_bytes: BigInt(300 * 1024),
    content: 'x'.repeat(256 * 1024),
  })
  assert.equal(limit.editable, false)
  sessionWith('只拿到前一段', 'v1')

  const result = await saveFile({ folder: FOLDER, path: PATH, locked: !limit.editable })
  await flush()

  assert.deepEqual(result, { kind: 'blocked' })
  assert.deepEqual(callsOf('fs.write'), [])
  const session = useFileEditorStore.getState().sessions[PATH]
  assert.equal(session.baseVersion, 'v1', '版本号没动')
  assert.equal(session.saving, false, '没置过保存中')
})

test('只读查看（viewingReadOnly）：同样拦住不写', async () => {
  resetPort()
  port.rpc = async (method) => {
    throw new Error(`不该发的 rpc: ${method}`)
  }
  sessionWith('正文', 'v2')
  const result = await saveFile({ folder: FOLDER, path: PATH, locked: true })
  assert.deepEqual(result, { kind: 'blocked' })
  assert.deepEqual(callsOf('fs.write'), [])
})

test('没上锁：正常带着 baseVersion 写一次，成功后版本号更新', async () => {
  resetPort()
  port.rpc = async (method) => {
    if (method === 'fs.write') return { version: 'v3', conflict: null }
    throw new Error(`没配的 rpc: ${method}`)
  }
  sessionWith('正文', 'v2')
  const result = await saveFile({ folder: FOLDER, path: PATH, locked: false })
  assert.deepEqual(result, { kind: 'saved', content: '改过' })
  assert.deepEqual(callsOf('fs.write'), [{
    folder: FOLDER,
    path: PATH,
    content: '改过',
    expected_version: 'v2',
  }])
  assert.equal(useFileEditorStore.getState().sessions[PATH].baseVersion, 'v3')
})