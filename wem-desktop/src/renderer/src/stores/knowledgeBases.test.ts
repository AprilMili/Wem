/**
 * 知识库列表的纯逻辑（node --test 跑，不碰网络与 store；-32004 的判定用真实的
 * api/knowledge 与 RpcError，WS 层由 storeHarness 的替身接管）
 *
 * 钉住四件事：全局那个认得出、排最前；列表变了以后选中谁；全局知识库没初始化过就当场 init；
 * 初始化时子文件夹名字的规矩。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import '../../test/storeHarness.ts'
import {
  DEFAULT_KNOWLEDGE_FOLDER,
  basesContaining,
  checkKnowledgeFolderName,
  openOrInit,
  pickSelection,
  toKnowledgeBases,
  type KnowledgeBase,
} from './knowledgeBases.ts'
// 真实的错误码判定与 RpcError：-32004 才算「还没初始化」，不当测试自写的谓词
const { isNotInitialized } = await import('@/api/knowledge.ts')
const { RpcError } = await import('@/api/wsClient.ts')

const PERSONAL = 'L:\\Users\\me\\.wem\\space'

function workspace(id: string, root: string, name: string) {
  return { id, root, name }
}

test('根等于个人空间路径的是全局，排最前；其余归它所在的那个文件夹', () => {
  const bases = toKnowledgeBases(
    [
      workspace('s1', 'L:\\proj\\WemNotes', 'WemNotes'),
      workspace('s2', 'L:\\生活\\笔记', '笔记'),
      workspace('s3', PERSONAL, 'space'),
    ],
    PERSONAL,
  )
  assert.deepEqual(
    bases.map((base) => ({ id: base.id, name: base.name, scope: base.scope })),
    [
      { id: 's3', name: 'space', scope: { kind: 'global' } },
      { id: 's1', name: 'WemNotes', scope: { kind: 'workbench', folder: 'L:\\proj' } },
      { id: 's2', name: '笔记', scope: { kind: 'workbench', folder: 'L:\\生活' } },
    ],
  )
})

test('个人空间路径和根写法不同（斜杠、大小写、尾部分隔符）也认得出是全局', () => {
  const bases = toKnowledgeBases([workspace('s1', 'l:/USERS/me/.wem/SPACE/', 'space')], PERSONAL)
  assert.deepEqual(
    bases.map((base) => base.scope),
    [{ kind: 'global' }],
  )
})

test('没设个人空间路径：没有全局，全部都归所在的文件夹', () => {
  const bases = toKnowledgeBases([workspace('s1', 'L:\\proj\\WemNotes', 'WemNotes')], '')
  assert.deepEqual(
    bases.map((base) => base.scope),
    [{ kind: 'workbench', folder: 'L:\\proj' }],
  )
})

test('工作台里发现的知识库归那个工作台文件夹：嵌套的也归工作台，不是根目录的上一层', () => {
  const workbenchOf = new Map([['L:\\proj\\docs\\notes', 'L:\\proj']])
  const bases = toKnowledgeBases(
    [workspace('s1', 'L:\\proj\\docs\\notes', 'notes'), workspace('s2', 'L:\\other\\WemNotes', 'WemNotes')],
    PERSONAL,
    workbenchOf,
  )
  assert.deepEqual(
    bases.map((base) => base.scope),
    [
      { kind: 'workbench', folder: 'L:\\proj' },
      { kind: 'workbench', folder: 'L:\\other' },
    ],
  )
})

test('列表刷新后选中谁：要的还在就留着，不在了回到全局，没有全局就是第一个，空表是 null', () => {
  const global: KnowledgeBase = { id: 's3', root: PERSONAL, name: 'space', scope: { kind: 'global' } }
  const wemNotes: KnowledgeBase = {
    id: 's1',
    root: 'L:\\proj\\WemNotes',
    name: 'WemNotes',
    scope: { kind: 'workbench', folder: 'L:\\proj' },
  }
  const list = [global, wemNotes]
  assert.deepEqual(pickSelection(list, 's1'), { current: 's1', root: 'L:\\proj\\WemNotes' })
  assert.deepEqual(pickSelection(list, 's9'), { current: 's3', root: PERSONAL })
  assert.deepEqual(pickSelection(list, null), { current: 's3', root: PERSONAL })
  assert.deepEqual(pickSelection([wemNotes], 's9'), { current: 's1', root: 'L:\\proj\\WemNotes' })
  assert.deepEqual(pickSelection([], 's1'), { current: null, root: null })
})

test('哪些知识库的根包住这个文件：嵌套时最深的排最前；文件不在它里面、或者就是根自己不算', () => {
  const outer: KnowledgeBase = {
    id: 's1',
    root: 'L:\\proj',
    name: 'proj',
    scope: { kind: 'workbench', folder: 'L:\\proj' },
  }
  const inner: KnowledgeBase = {
    id: 's2',
    root: 'L:\\proj\\笔记',
    name: '笔记',
    scope: { kind: 'workbench', folder: 'L:\\proj' },
  }
  const other: KnowledgeBase = {
    id: 's3',
    root: 'L:\\别的',
    name: '别的',
    scope: { kind: 'workbench', folder: 'L:\\别的' },
  }
  const list = [outer, inner, other]
  assert.deepEqual(
    basesContaining(list, 'L:\\proj\\笔记\\资料\\一篇.wemd').map((base) => base.id),
    ['s2', 's1'],
  )
  assert.deepEqual(basesContaining(list, 'L:\\proj\\根上的.wemd').map((base) => base.id), ['s1'])
  assert.deepEqual(
    basesContaining(list, 'L:\\proj\\笔记').map((base) => base.id),
    ['s1'],
    '路径就是内层知识库的根：不算它自己的文件，但它在外层知识库的树里',
  )
  assert.deepEqual(basesContaining(list, 'L:\\proj'), [], '路径就是知识库的根，不是它里面的文件')
  assert.deepEqual(basesContaining(list, 'L:\\别处\\一篇.wemd'), [])
})

test('初始化成功后：新知识库进列表并归它的文件夹，选中的换成它，原来的都还在', () => {
  const after = toKnowledgeBases(
    [workspace('s3', PERSONAL, 'space'), workspace('s4', 'L:\\proj\\WemNotes', 'WemNotes')],
    PERSONAL,
  )
  assert.deepEqual(
    after.map((base) => ({ id: base.id, scope: base.scope })),
    [
      { id: 's3', scope: { kind: 'global' } },
      { id: 's4', scope: { kind: 'workbench', folder: 'L:\\proj' } },
    ],
  )
  assert.deepEqual(pickSelection(after, 's4'), { current: 's4', root: 'L:\\proj\\WemNotes' })
})

test('初始化时子文件夹的名字：默认 WemNotes，空、点开头、带斜杠都不行', () => {
  assert.equal(DEFAULT_KNOWLEDGE_FOLDER, 'WemNotes')
  assert.equal(checkKnowledgeFolderName('WemNotes'), null)
  assert.equal(checkKnowledgeFolderName('我的笔记'), null)
  assert.match(checkKnowledgeFolderName('') ?? '', /不能为空/)
  assert.match(checkKnowledgeFolderName('.notes') ?? '', /点开头/)
  assert.match(checkKnowledgeFolderName('a/b') ?? '', /斜杠/)
  assert.match(checkKnowledgeFolderName('a\\b') ?? '', /斜杠/)
})

test('全局知识库还没初始化过：open 拒 -32004 时当场 init，新句柄进列表并选中它', async () => {
  const notInitialized = new RpcError(-32004, '文件夹在，但还不是知识库')
  const calls: string[] = []
  const workspace = await openOrInit(
    {
      open: async (path) => {
        calls.push(`open:${path}`)
        throw notInitialized
      },
      init: async (path) => {
        calls.push(`init:${path}`)
        return { id: 's9', root: path, name: 'space' }
      },
      isNotInitialized,
    },
    PERSONAL,
  )
  assert.deepEqual(calls, [`open:${PERSONAL}`, `init:${PERSONAL}`])
  const list = toKnowledgeBases([workspace], PERSONAL)
  assert.deepEqual(pickSelection(list, workspace.id), { current: 's9', root: PERSONAL })
})

test('全局知识库已经初始化过：open 成功就不再 init', async () => {
  const calls: string[] = []
  const opened = workspace('s3', PERSONAL, 'space')
  const result = await openOrInit(
    {
      open: async (path) => {
        calls.push(`open:${path}`)
        return opened
      },
      init: async (path) => {
        calls.push(`init:${path}`)
        return workspace('s9', path, 'space')
      },
      isNotInitialized,
    },
    PERSONAL,
  )
  assert.deepEqual(result, opened)
  assert.deepEqual(calls, [`open:${PERSONAL}`])
})

test('open 因为别的错被拒（连不上等）：不 init，原样抛', async () => {
  const failure = new RpcError(-32603, '连不上 daemon')
  const calls: string[] = []
  await assert.rejects(
    openOrInit(
      {
        open: async (path) => {
          calls.push(`open:${path}`)
          throw failure
        },
        init: async (path) => {
          calls.push(`init:${path}`)
          return workspace('s9', path, 'space')
        },
        isNotInitialized,
      },
      PERSONAL,
    ),
    (error: unknown) => error === failure,
  )
  assert.deepEqual(calls, [`open:${PERSONAL}`])
})