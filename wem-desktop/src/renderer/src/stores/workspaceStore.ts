/**
 * workspaceStore — 知识库工作空间的句柄
 *
 * 知识库只有一个（全局）：个人空间那条数据路径（folderStore.personalDir）下的 .wem，工作台没有
 * 自己的知识库。工作空间由 daemon 打开，交回一个句柄；文档、@ 引用、命令面板都带着它调接口。
 * 句柄只在一回 daemon 进程里有效，所以不记句柄、也不列表：启动时按个人空间路径重新打开拿回句柄，
 * 改了路径由设置再开一次。
 *
 * 打开失败记在 error 里，由右侧的知识库视图显示；动作本身把错误抛给调用方。
 */

import { create } from 'zustand'
import { openWorkspace } from '@/api/knowledge'
import { wemBridge } from '@/api/wemBridge'
import { wsClient } from '@/api/wsClient'
import { describeConnectionFailure } from '@/api/daemonStatus'
import { useFolderStore } from '@/stores/folderStore'

interface WorkspaceStore {
  /** 当前工作空间的句柄。没打开文件夹、或 daemon 没起来时是 null */
  current: string | null
  /** 工作空间根目录的规范路径（daemon 给的）。磁盘上的 .wemd 要按它算相对路径才对得上知识库里的文档 */
  root: string | null
  /** 最近一次打开失败的原因；成功之后清掉 */
  error: string | null
  /** 启动时按个人空间路径把句柄找回来（已经开着的交回原句柄，幂等） */
  init(): Promise<void>
  /** 打开个人空间那条路径成为工作空间 */
  open(path: string): Promise<void>
}

/** 「连上就重开一次」只挂一次（init 被重复调用也不叠） */
let openRetryHooked = false

export const useWorkspaceStore = create<WorkspaceStore>((set, get) => ({
  current: null,
  root: null,
  error: null,

  async init() {
    const dir = useFolderStore.getState().personalDir
    if (dir === '') return
    // 启动那一下 WS 可能还没连上（open 会被拒）：连上之前失败就等连接打开再开一次
    const attempt = (): void => {
      void get().open(dir).catch(() => undefined)
    }
    await attempt()
    // 每次连上都试一次：已经开着时 open 幂等（daemon 交回原句柄）
    if (!openRetryHooked) {
      openRetryHooked = true
      wsClient.onOpen(attempt)
    }
  },

  async open(path) {
    set({ error: null })
    // rpc 在 WS 未 OPEN 时立即拒绝：先等建连（main.tsx 的 connect 不等待）
    await wsClient.connect().catch(() => {})
    try {
      // 个人空间的路径第一次用之前还没有它（默认的 ~/.wem/space 没人建）：daemon 只开已经存在的文件夹
      await wemBridge()?.app.ensureDir(path)
      const workspace = await openWorkspace(path)
      set({ current: workspace.id, root: workspace.root })
    } catch (error) {
      const message = `无法打开工作空间：${describeConnectionFailure(error)}`
      set({ error: message })
      throw new Error(message)
    }
  },
}))