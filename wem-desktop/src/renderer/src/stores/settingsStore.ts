/**
 * settingsStore — 统一设置管理（后端优先 + localStorage 缓存）
 */
import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import * as settingsApi from '@/api/settings'

export interface EditorSettings {
  headingNumbering: boolean
  codeBlockWrap: boolean
}

export interface WemSettings {
  editor: EditorSettings
}

const DEFAULT_EDITOR: EditorSettings = {
  headingNumbering: false,
  codeBlockWrap: false,
}

const DEFAULT_SETTINGS: WemSettings = {
  editor: DEFAULT_EDITOR,
}

/**
 * settings.get 拿到的整份原文：settings.json 是共享文档，别的顶层键（theme 等）也要原样带着。
 * 写回只换 editor 子树，整份发回去；还没读到过原文件（remoteRaw = null）就不发，免得盖掉
 * 不知道的键。原文放在 store 里而不是模块级：测试与重置跟着 store 状态走。
 */

interface SettingsStore {
  settings: WemSettings
  /** settings.get 拿到的整份原文；null = 还没读到过 */
  remoteRaw: Record<string, unknown> | null
  loaded: boolean
  loadRemote: () => Promise<void>
  updateEditor: <K extends keyof EditorSettings>(key: K, value: EditorSettings[K]) => void
  resetEditor: () => void
  /** 测试用：回到没读过远程原文、默认设置的初始状态 */
  resetForTest: () => void
}

export const useSettingsStore = create<SettingsStore>()(
  persist(
    (set, get) => ({
      settings: DEFAULT_SETTINGS,
      remoteRaw: null,
      loaded: false,

      loadRemote: async () => {
        try {
          const remote = await settingsApi.getSettings()
          set({
            remoteRaw: remote,
            settings: {
              editor: { ...DEFAULT_EDITOR, ...(remote.editor as Partial<EditorSettings>) },
            },
            loaded: true,
          })
        } catch {
          set({ loaded: true })
        }
      },

      updateEditor: (key, value) => {
        const editor = { ...get().settings.editor, [key]: value }
        const raw = get().remoteRaw
        if (raw === null) {
          set({ settings: { ...get().settings, editor } })
          return
        }
        const next = { ...raw, editor }
        set({ settings: { ...get().settings, editor }, remoteRaw: next })
        settingsApi
          .saveSettings(next)
          .catch((error) => console.error('[settings] save editor', key, error))
      },

      resetEditor: () => {
        const raw = get().remoteRaw
        if (raw === null) {
          set({ settings: { ...get().settings, editor: DEFAULT_EDITOR } })
          return
        }
        const next = { ...raw, editor: DEFAULT_EDITOR }
        set({ settings: { ...get().settings, editor: DEFAULT_EDITOR }, remoteRaw: next })
        settingsApi
          .saveSettings(next)
          .catch((error) => console.error('[settings] save editor', 'reset', error))
      },

      resetForTest: () => {
        set({ settings: DEFAULT_SETTINGS, remoteRaw: null, loaded: false })
      },

    }),
    {
      name: 'wem-settings-cache',
      partialize: (s) => ({ settings: s.settings }),
    },
  ),
)
