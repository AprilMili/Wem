/**
 * folderStore — 桌面端的几个文件夹：个人空间在哪、工作台选的是哪个、打开过哪些
 *
 * 没有上下文这回事：工作台选中的文件夹只是工作台视图自己的参数（文件树与对话列表按它列），
 * 不影响窗口区、不影响别的视图；个人空间的路径是个人对话的工作目录，也是知识库的根。
 * 两样都持久化在 localStorage，读回来按字段校验，坏一个回那一个的默认。
 */

import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { wemBridge } from '@/api/wemBridge'
import { joinSegments } from '@/lib/paths'

/** 个人空间的默认数据路径：家目录下的 .wem/space（与 daemon 的 wem_home 同一个根）；纯浏览器调试没有家目录 */
export function defaultPersonalDir(): string {
  const home = wemBridge()?.app.homeDir
  return home === undefined ? '' : joinSegments(home, ['.wem', 'space'])
}

interface FoldersState {
  /** 个人空间的数据路径（个人对话的工作目录，知识库在它下面的 .wem/）；空串 = 还没有 */
  personalDir: string
  /** 工作台选中的文件夹（绝对路径）；null = 还没选 */
  dir: string | null
  /** 打开过的文件夹（最近的在前） */
  recent: string[]
}

interface FoldersActions {
  setPersonalDir(dir: string): void
  /** 选一个文件夹当工作台：记进最近列表的最前 */
  setDir(dir: string | null): void
  /** 从最近列表里移走（不动磁盘）；移走的正是选中的就清空选中 */
  forget(dir: string): void
}

export const useFolderStore = create<FoldersState & FoldersActions>()(
  persist(
    (set, get) => ({
      personalDir: defaultPersonalDir(),
      dir: null,
      recent: [],

      setPersonalDir: (dir) => set({ personalDir: dir }),

      setDir: (dir) =>
        set({
          dir,
          recent: dir === null ? get().recent : [dir, ...get().recent.filter((folder) => folder !== dir)],
        }),

      forget: (dir) =>
        set({
          recent: get().recent.filter((folder) => folder !== dir),
          dir: get().dir === dir ? null : get().dir,
        }),
    }),
    {
      name: 'wem-folders',
      partialize: (state): FoldersState => ({ personalDir: state.personalDir, dir: state.dir, recent: state.recent }),
      merge: (persisted, current) => {
        const stored = (typeof persisted === 'object' && persisted !== null ? persisted : {}) as Partial<
          Record<keyof FoldersState, unknown>
        >
        return {
          ...current,
          personalDir: typeof stored.personalDir === 'string' ? stored.personalDir : current.personalDir,
          dir: typeof stored.dir === 'string' ? stored.dir : null,
          recent: Array.isArray(stored.recent) ? stored.recent.filter(isString) : [],
        }
      },
    },
  ),
)

function isString(value: unknown): value is string {
  return typeof value === 'string'
}
