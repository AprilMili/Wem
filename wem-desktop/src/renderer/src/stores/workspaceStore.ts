/**
 * workspaceStore — 打开着的知识库，和全局那个的句柄
 *
 * 知识库有两种作用域：全局一个，在个人空间那条数据路径（folderStore.personalDir）下；工作台里还可以
 * 有若干个，打开工作台文件夹时在树里认出来的（workspaces.discover）或者在它下面新建的。daemon 开着哪些
 * 就列哪些（workspaces.list），这里记着列表和全局那个的句柄、根目录；右侧知识库面板、文档、@ 引用、
 * 命令面板都只认全局那个。工作台里的那些按作用域归到各自的文件夹，由左侧工作台区块逐个展开。
 *
 * 句柄只在一回 daemon 进程里有效，所以列表与句柄都不持久化：启动时按个人空间路径打开全局那个
 * （幂等；它还没初始化过就当场建 .wem，那是我们自己的数据目录），拉到列表并记下全局句柄；连上就重试
 * 一次，个人空间路径每次现读（设置里可能改过）。工作台选中的文件夹一变就去它的树里找知识库，找到的逐个
 * 打开、归那个工作台文件夹。在工作台文件夹下初始化新知识库（initIn）成功后刷新列表。
 *
 * 打开失败记在 error 里，由右侧的知识库视图显示；动作本身把错误抛给调用方。
 */

import { create } from 'zustand'
import {
  closeWorkspace,
  discoverWorkspaces,
  initWorkspace,
  isBadRequest,
  isNotInitialized,
  listWorkspaces,
  openWorkspace,
} from '@/api/knowledge'
import { wemBridge } from '@/api/wemBridge'
import { wsClient } from '@/api/wsClient'
import { describeConnectionFailure } from '@/api/daemonStatus'
import { joinSegments, sameFolder } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import {
  basesInWorkbench,
  checkKnowledgeFolderName,
  openOrInit,
  pickGlobal,
  toKnowledgeBases,
  type KnowledgeBase,
} from '@/stores/knowledgeBases'

interface WorkspaceStore {
  /** 打开着的知识库：全局那个排最前，其余按根路径排 */
  list: KnowledgeBase[]
  /** 全局知识库的句柄（右侧面板只认它）；没有全局时是 null */
  current: string | null
  /** 全局知识库的根目录规范路径（daemon 给的） */
  root: string | null
  /** 最近一次打开失败的原因；成功之后清掉 */
  error: string | null
  /** 启动时把个人空间那个全局知识库打开并记下句柄（已经开着的交回原句柄，幂等） */
  init(): Promise<void>
  /** 打开个人空间那条路径上的全局知识库；还没初始化过就当场初始化（工作台文件夹不自动建，见 initIn） */
  open(path: string): Promise<void>
  /** 重新拉一遍打开着的知识库；全局句柄跟着列表更新 */
  refresh(): Promise<void>
  /** 当前工作台（folder）里的知识库根：文件树列目录时跳过它们（工作台文件夹自己就是知识库时只隐 .wem） */
  rootsInWorkbench(folder: string | null): string[]
  /** 关掉不属于 keepFolder 这个工作台的已打开知识库（全局不动），清掉归属表并刷新列表 */
  closeOtherWorkbenches(keepFolder: string | null): Promise<void>
  /** 换工作台：先关旧工作台的，再去新工作台的树里发现并打开；folder 为 null 只关不发现 */
  switchWorkbench(folder: string | null): Promise<void>
  /** 按根路径找开着的知识库；没有就 workspaces.open 懒重开（只读、幂等），返回句柄；失败原样抛 */
  ensureOpenByRoot(root: string): Promise<string>
  /** 在工作台文件夹底下建一个子文件夹并把它初始化成知识库，成功后刷新列表 */
  initIn(folder: string, name: string): Promise<void>
  /** 去工作台文件夹的树里找知识库：找到的逐个打开、归那个文件夹，一个都没有就只刷新列表 */
  discover(folder: string): Promise<void>
}

/** 「连上就重开一次」只挂一次（init 被重复调用也不叠） */
let openRetryHooked = false

/** 哪些知识库根是在哪个工作台文件夹里认出来的：发现到的、在那里初始化出来的。列表刷新时按它算归属 */
const workbenchOf = new Map<string, string>()

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export const useWorkspaceStore = create<WorkspaceStore>((set, get) => ({
  list: [],
  current: null,
  root: null,
  error: null,

  async init() {
    // 启动那一下 WS 可能还没连上（open 会被拒）：连上之前失败就等连接打开再开一次
    const attempt = (): void => {
      const { personalDir, dir: workbench } = useFolderStore.getState()
      void (personalDir === '' ? get().refresh() : get().open(personalDir)).catch(() => undefined)
      // 工作台选了文件夹：关掉别的、去它的树里找知识库；没选就只关掉残留的工作台知识库
      void get().switchWorkbench(workbench).catch(() => undefined)
    }
    await attempt()
    // 每次连上都试一次：已经开着时 open 幂等（daemon 交回原句柄）
    if (!openRetryHooked) {
      openRetryHooked = true
      wsClient.onOpen(attempt)
      // 换工作台文件夹：先关旧工作台的知识库，再去新文件夹的树里找
      useFolderStore.subscribe((state, prev) => {
        if (state.dir !== prev.dir) {
          void get().switchWorkbench(state.dir).catch(() => undefined)
        }
      })
    }
  },

  async open(path) {
    set({ error: null })
    // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
    await wsClient.connect().catch(() => {})
    try {
      // 个人空间的路径第一次用之前还没有它（默认的 ~/.wem/space 没人建）：daemon 只开已经存在的文件夹
      await wemBridge()?.app.ensureDir(path)
      // 个人空间是我们自己的数据目录：还没初始化过（daemon 的 open 只读，回 -32004）就当场初始化
      const workspace = await openOrInit({ open: openWorkspace, init: initWorkspace, isNotInitialized }, path)
      await get().refresh()
      // 打开的就是全局那个：右侧面板、@ 引用与命令面板都只认它
      set({ current: workspace.id, root: workspace.root })
    } catch (error) {
      const message = `无法打开知识库：${describeConnectionFailure(error)}`
      set({ error: message })
      throw new Error(message)
    }
  },

  async refresh() {
    const listed = await listWorkspaces()
    const list = toKnowledgeBases(listed, useFolderStore.getState().personalDir, workbenchOf)
    set({ list, ...pickGlobal(list) })
  },

  rootsInWorkbench(folder) {
    return basesInWorkbench(get().list, folder).map((base) => base.root)
  },

  async closeOtherWorkbenches(keepFolder) {
    const stale = get().list.filter(
      (base) =>
        base.scope.kind === 'workbench' &&
        (keepFolder === null || !sameFolder(base.scope.folder, keepFolder)),
    )
    if (stale.length === 0) return
    for (const base of stale) {
      try {
        await closeWorkspace(base.id)
      } catch (error) {
        console.warn(`[knowledge] 关掉工作台知识库失败：${base.root}`, error)
      }
      workbenchOf.delete(base.root)
    }
    // 先本地摘掉：切走之后旧库不该还留在列表里；refresh 再跟 daemon 对齐
    const staleRoots = new Set(stale.map((base) => base.root))
    set((state) => ({ list: state.list.filter((base) => !staleRoots.has(base.root)) }))
    await get().refresh()
  },

  async switchWorkbench(folder) {
    await get().closeOtherWorkbenches(folder)
    if (folder === null) {
      await get().refresh()
      return
    }
    await get().discover(folder)
  },

  async ensureOpenByRoot(root) {
    const existing = get().list.find((base) => sameFolder(base.root, root))
    if (existing !== undefined) return existing.id
    await wsClient.connect().catch(() => {})
    const info = await openWorkspace(root)
    const base = toKnowledgeBases([info], useFolderStore.getState().personalDir, workbenchOf)[0]
    const rest = get().list.filter((item) => item.id !== base.id && !sameFolder(item.root, base.root))
    const globals = rest.filter((item) => item.scope.kind === 'global')
    const workbench = rest.filter((item) => item.scope.kind !== 'global')
    const list =
      base.scope.kind === 'global'
        ? [base, ...workbench]
        : [...globals, ...workbench, base]
    set({ list, ...pickGlobal(list) })
    return base.id
  },

  async discover(folder) {
    await wsClient.connect().catch(() => {})
    const found = await discoverWorkspaces(folder)
    // 只打开树里找到的知识库（工作台根自身不算知识库）：workspaces.open 只读不写盘，
    // 已经开着的交回原句柄。一个打不开不挡别的
    const paths = found
      .map((item) => item.path)
      .filter((path) => !sameFolder(path, folder))
      .filter(
        (candidate, index, all) => all.findIndex((other) => sameFolder(other, candidate)) === index,
      )
    for (const path of paths) {
      try {
        const workspace = await openWorkspace(path)
        workbenchOf.set(workspace.root, folder)
      } catch (error) {
        // 发现出来的都是知识库路径；打不开（被别人移走、没权限）就记一句，不挡别的库
        console.warn(`[knowledge] 发现的知识库打不开：${path}`, error)
      }
    }
    await get().refresh()
  },

  async initIn(folder, name) {
    const invalid = checkKnowledgeFolderName(name)
    if (invalid !== null) throw new Error(invalid)
    await wsClient.connect().catch(() => {})
    const path = joinSegments(folder, [name])
    // 先看这个位置现在是什么：已经是知识库就直接打开它；存在但不是知识库的不往里写 .wem
    try {
      await openWorkspace(path)
      await get().discover(folder)
      return
    } catch (error) {
      if (isNotInitialized(error)) {
        throw new Error(`文件夹「${name}」已经存在，但它还不是知识库；换个名字再试`)
      }
      // 位置还不在（或者它是个文件）：往下建；别的错（连不上等）原样抛
      if (!isBadRequest(error)) throw error
    }
    // 新子文件夹要本机建：daemon 的 workspaces.init 只初始化已经存在的文件夹；纯浏览器调试里没有桥
    const bridge = wemBridge()
    if (bridge === null) throw new Error('初始化知识库只在桌面端可用')
    try {
      await bridge.app.ensureDir(path)
    } catch (cause) {
      throw new Error(`建不出文件夹「${name}」：${describe(cause)}`)
    }
    const workspace = await initWorkspace(path).catch((cause: unknown) => {
      throw new Error(`初始化「${name}」失败：${describe(cause)}`)
    })
    workbenchOf.set(workspace.root, folder)
    await get().refresh()
  },
}))
