/**
 * contextStore — 全局单一上下文：此刻在个人空间，还是在哪个工作台
 *
 * 个人空间与工作台是同一种东西（contextModel 的 Context），同一时刻只有一个。切换从这里走：
 * 记下工作台列表、换当前文件夹（folderStore 只是它的一份快照，不再自己持久化）。侧边栏与窗口区
 * 的标签各自按上下文取自己那份（windowStore 订阅这里）。切换的其余副作用——会话载入这个文件夹的、
 * 知识库打开这个文件夹的——不在 store 里，见 lib/enterContext。
 *
 * 持久化用 localStorage：当前上下文、工作台列表（最近的在前）、个人空间路径，重启原样恢复。
 * 读回来按字段校验，坏一个回那一个的默认，不连累别的。
 */

import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { wemBridge } from '@/api/wemBridge'
import { joinSegments } from '@/lib/paths'
import { folderOfContext } from '@/layout/contextModel'
import type { Context } from '@/layout/contextModel'
import { useFolderStore } from '@/stores/folderStore'

/** 个人空间的默认数据路径：家目录下的 .wem/space（与 daemon 的 wem_home 同一个根）；纯浏览器调试没有家目录 */
export function defaultPersonalDir(): string {
  const home = wemBridge()?.app.homeDir
  return home === undefined ? '' : joinSegments(home, ['.wem', 'space'])
}

interface PersistedContext {
  current: Context
  /** 打开过的工作台（文件夹绝对路径），最近的在前 */
  workbenches: string[]
  /** 个人空间的数据路径 */
  personalDir: string
}

interface ContextStore extends PersistedContext {
  /** 切到某个上下文：记下工作台、换当前文件夹。会话与知识库的重接管在 lib/enterContext */
  activate(context: Context): void
  /** 从列表里移走一个工作台（不动磁盘）；移走的正是当前的就回个人空间 */
  closeWorkbench(folder: string): void
  setPersonalDir(dir: string): void
}

export const useContextStore = create<ContextStore>()(
  persist(
    (set, get) => ({
      current: { kind: 'personal' },
      workbenches: [],
      personalDir: defaultPersonalDir(),

      activate(context) {
        // 工作台记进列表并挪到最前（最近的在前）；个人空间不动列表
        const workbenches =
          context.kind === 'workbench' && context.folder !== undefined
            ? [context.folder, ...get().workbenches.filter((folder) => folder !== context.folder)]
            : get().workbenches
        set({ current: context, workbenches })
        useFolderStore.getState().setDir(folderOfContext(context, get().personalDir))
      },

      closeWorkbench(folder) {
        set({ workbenches: get().workbenches.filter((candidate) => candidate !== folder) })
        const { current } = get()
        if (current.kind === 'workbench' && current.folder === folder) get().activate({ kind: 'personal' })
      },

      setPersonalDir(dir) {
        set({ personalDir: dir })
        if (get().current.kind === 'personal') {
          useFolderStore.getState().setDir(folderOfContext(get().current, dir))
        }
      },
    }),
    {
      name: 'wem-context',
      partialize: (state): PersistedContext => ({
        current: state.current,
        workbenches: state.workbenches,
        personalDir: state.personalDir,
      }),
      merge: (persisted, current) => {
        const stored = (typeof persisted === 'object' && persisted !== null ? persisted : {}) as Partial<
          Record<keyof PersistedContext, unknown>
        >
        return {
          ...current,
          current: isContext(stored.current) ? stored.current : current.current,
          workbenches: Array.isArray(stored.workbenches) ? stored.workbenches.filter(isString) : [],
          personalDir: typeof stored.personalDir === 'string' ? stored.personalDir : current.personalDir,
        }
      },
      onRehydrateStorage: () => (state) => {
        // 读回持久化的那份后，当前文件夹按它算（folderStore 自己不再持久化）
        if (state !== undefined) useFolderStore.getState().setDir(folderOfContext(state.current, state.personalDir))
      },
    },
  ),
)

function isString(value: unknown): value is string {
  return typeof value === 'string'
}

function isContext(value: unknown): value is Context {
  if (typeof value !== 'object' || value === null) return false
  const { kind, folder } = value as { kind?: unknown; folder?: unknown }
  if (kind === 'personal') return true
  return kind === 'workbench' && (folder === undefined || typeof folder === 'string')
}