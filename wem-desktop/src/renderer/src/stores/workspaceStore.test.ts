/**
 * workspaceStore 的工作台知识库根集合与切换工作台时的开关句柄
 * （node --test 跑；RPC 由 storeHarness 的替身接管）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { callsOf, port, resetPort } from '../../test/storeHarness.ts'
import type { KnowledgeBase } from './knowledgeBases.ts'

const { useWorkspaceStore } = await import('@/stores/workspaceStore.ts')
const { useFolderStore } = await import('@/stores/folderStore.ts')

const GLOBAL: KnowledgeBase = {
  id: 'g',
  root: 'L:\\Users\\me\\.wem\\space',
  name: 'space',
  scope: { kind: 'global' },
}
const WORKBENCH: KnowledgeBase = {
  id: 'w',
  root: 'L:\\proj\\WemNotes',
  name: 'WemNotes',
  scope: { kind: 'workbench', folder: 'L:\\proj' },
}
const ROOT_SELF: KnowledgeBase = {
  id: 'r',
  root: 'L:\\proj',
  name: 'proj',
  scope: { kind: 'workbench', folder: 'L:\\proj' },
}
const OTHER: KnowledgeBase = {
  id: 'o',
  root: 'L:\\other\\WemNotes',
  name: 'WemNotes',
  scope: { kind: 'workbench', folder: 'L:\\other' },
}

test('当前工作台的知识库根集合：只含这个工作台里的（含嵌套），全局、别的工作台与根自身不算', () => {
  useWorkspaceStore.setState({ list: [GLOBAL, WORKBENCH, ROOT_SELF, OTHER] })
  assert.deepEqual(useWorkspaceStore.getState().rootsInWorkbench('l:/PROJ'), ['L:\\proj\\WemNotes'])
  assert.deepEqual(useWorkspaceStore.getState().rootsInWorkbench(null), [])
})

test('没有打开任何知识库时根集合是空的', () => {
  useWorkspaceStore.setState({ list: [] })
  assert.deepEqual(useWorkspaceStore.getState().rootsInWorkbench('L:\\proj'), [])
})

function ws(id: string, root: string, name: string) {
  return { id, root, name }
}

test('切换工作台：旧工作台的被 workspaces.close 关掉（全局不关），列表只剩新工作台发现的与全局', async () => {
  resetPort()
  const PERSONAL = 'L:\\Users\\me\\.wem\\space'
  const OLD_FOLDER = 'L:\\oldproj'
  const OLD_ROOT = 'L:\\oldproj\\WemNotes'
  const NEW_FOLDER = 'L:\\newproj'
  const NEW_ROOT = 'L:\\newproj\\WemNotes'
  useFolderStore.setState({ personalDir: PERSONAL })
  const oldBase: KnowledgeBase = {
    id: 'old',
    root: OLD_ROOT,
    name: 'WemNotes',
    scope: { kind: 'workbench', folder: OLD_FOLDER },
  }
  useWorkspaceStore.setState({
    list: [{ ...GLOBAL }, oldBase],
    current: GLOBAL.id,
    root: GLOBAL.root,
    error: null,
  })
  let open = [ws('g', PERSONAL, 'space'), ws('old', OLD_ROOT, 'WemNotes')]
  const opened: string[] = []
  port.rpc = async (method, params) => {
    const p = params as { path?: string; workspace?: string }
    if (method === 'workspaces.close') {
      open = open.filter((item) => item.id !== p.workspace)
      return {}
    }
    if (method === 'workspaces.list') return { workspaces: open }
    if (method === 'workspaces.discover') {
      assert.equal(p.path, NEW_FOLDER)
      return { workspaces: [{ path: NEW_ROOT, name: 'WemNotes' }] }
    }
    if (method === 'workspaces.open') {
      opened.push(p.path ?? '')
      if (p.path !== NEW_ROOT) throw new Error(`不该打开：${p.path}`)
      const next = ws('new', NEW_ROOT, 'WemNotes')
      if (!open.some((item) => item.id === next.id)) open.push(next)
      return { workspace: next }
    }
    throw new Error(`没配的 rpc: ${method}`)
  }

  await useWorkspaceStore.getState().switchWorkbench(NEW_FOLDER)

  assert.deepEqual(callsOf('workspaces.close'), [{ workspace: 'old' }])
  assert.deepEqual(opened, [NEW_ROOT])
  const state = useWorkspaceStore.getState()
  assert.deepEqual(state.list.map((base) => base.id), ['g', 'new'])
  assert.deepEqual(state.list.map((base) => base.scope), [
    { kind: 'global' },
    { kind: 'workbench', folder: NEW_FOLDER },
  ])
  assert.deepEqual(state.rootsInWorkbench(NEW_FOLDER), [NEW_ROOT])
  assert.deepEqual(state.rootsInWorkbench(OLD_FOLDER), [])
  assert.equal(state.current, 'g')
})

test('切换工作台后标签激活：按根 workspaces.open 懒重开，回到列表并能再当句柄用', async () => {
  resetPort()
  const OLD_ROOT = 'L:\\oldproj\\WemNotes'
  useFolderStore.setState({ personalDir: GLOBAL.root })
  useWorkspaceStore.setState({
    list: [{ ...GLOBAL }],
    current: GLOBAL.id,
    root: GLOBAL.root,
    error: null,
  })
  port.rpc = async (method, params) => {
    const p = params as { path?: string }
    if (method === 'workspaces.open') {
      assert.equal(p.path, OLD_ROOT)
      return { workspace: ws('old2', OLD_ROOT, 'WemNotes') }
    }
    throw new Error(`没配的 rpc: ${method}`)
  }

  const id = await useWorkspaceStore.getState().ensureOpenByRoot(OLD_ROOT)

  assert.equal(id, 'old2')
  assert.deepEqual(useWorkspaceStore.getState().list.map((base) => base.id), ['g', 'old2'])
  assert.deepEqual(callsOf('workspaces.open'), [{ path: OLD_ROOT }])
  // 已经在列表里就不再打 RPC
  assert.equal(await useWorkspaceStore.getState().ensureOpenByRoot('l:/OLDproj/wemnotes'), 'old2')
  assert.equal(callsOf('workspaces.open').length, 1)
})

test('按根懒重开失败：原样抛出，列表与全局句柄不动', async () => {
  resetPort()
  const MISSING = 'L:\\gone\\WemNotes'
  useWorkspaceStore.setState({
    list: [{ ...GLOBAL }],
    current: GLOBAL.id,
    root: GLOBAL.root,
    error: null,
  })
  port.rpc = async (method) => {
    if (method === 'workspaces.open') throw new Error('文件夹不存在')
    throw new Error(`没配的 rpc: ${method}`)
  }

  await assert.rejects(() => useWorkspaceStore.getState().ensureOpenByRoot(MISSING), /文件夹不存在/)
  assert.deepEqual(useWorkspaceStore.getState().list.map((base) => base.id), ['g'])
  assert.equal(useWorkspaceStore.getState().current, 'g')
  assert.equal(useWorkspaceStore.getState().error, null)
})
