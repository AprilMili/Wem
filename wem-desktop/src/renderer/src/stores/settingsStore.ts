/**
 * settingsStore — 统一设置管理（后端优先 + localStorage 缓存）
 */
import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import * as settingsApi from '@/api/settings'
import { wsClient } from '@/api/wsClient'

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
  /** 读 daemon 上的设置失败的原因；重试读成功后清掉 */
  loadError: string | null
  /** 回写失败（或没读到原文、改动没落盘）的原因；下一次成功写入后清掉 */
  saveError: string | null
  loadRemote: () => Promise<void>
  updateEditor: <K extends keyof EditorSettings>(key: K, value: EditorSettings[K]) => void
  resetEditor: () => void
  /** 测试用：回到没读过远程原文、默认设置的初始状态 */
  resetForTest: () => void
}

/** 在途回写的序号：连点两下开关时，先发的那次失败不能盖掉后一次的成功 */
let saveSeq = 0
/** 断线重连后补读设置：onOpen 只挂一次 */
let openHookInstalled = false

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** 没连上时 rpc 直接拒（见 wsClient）：这不是读取失败，等 onOpen 再读 */
function isNotConnected(error: unknown): boolean {
  const message = describe(error)
  return message.includes('WS 未连接') || message.includes('等待重连超时')
}

export const useSettingsStore = create<SettingsStore>()(
  persist(
    (set, get) => ({
      settings: DEFAULT_SETTINGS,
      remoteRaw: null,
      loaded: false,
      loadError: null,
      saveError: null,

      loadRemote: async () => {
        // 启动时主进程可能还没把 WS 连上：先登记「连上补读」，别把未连接当读取失败显示
        if (!openHookInstalled) {
          openHookInstalled = true
          wsClient.onOpen(() => {
            if (get().remoteRaw === null) void get().loadRemote()
          })
        }
        await wsClient.connect().catch(() => {})
        try {
          const remote = await settingsApi.getSettings()
          set({
            remoteRaw: remote,
            settings: {
              editor: { ...DEFAULT_EDITOR, ...(remote.editor as Partial<EditorSettings>) },
            },
            loaded: true,
            loadError: null,
            saveError: null,
          })
        } catch (error) {
          if (isNotConnected(error)) {
            set({ loadError: null })
            return
          }
          set({ loaded: true, loadError: `读取设置失败：${describe(error)}` })
        }
      },

      updateEditor: (key, value) => {
        const editor = { ...get().settings.editor, [key]: value }
        const raw = get().remoteRaw
        if (raw === null) {
          set({
            settings: { ...get().settings, editor },
            saveError: '还没读到 daemon 上的设置文件，这次改动不会回写（免得盖掉别的设置）；先重试读取',
          })
          return
        }
        const next = { ...raw, editor }
        set({ settings: { ...get().settings, editor }, remoteRaw: next, saveError: null })
        const seq = ++saveSeq
        settingsApi
          .saveSettings(next)
          .then(() => {
            if (seq === saveSeq) set({ saveError: null })
          })
          .catch((error: unknown) => {
            if (seq === saveSeq) set({ saveError: `保存设置失败：${describe(error)}` })
          })
      },

      resetEditor: () => {
        const raw = get().remoteRaw
        if (raw === null) {
          set({
            settings: { ...get().settings, editor: DEFAULT_EDITOR },
            saveError: '还没读到 daemon 上的设置文件，这次改动不会回写（免得盖掉别的设置）；先重试读取',
          })
          return
        }
        const next = { ...raw, editor: DEFAULT_EDITOR }
        set({ settings: { ...get().settings, editor: DEFAULT_EDITOR }, remoteRaw: next, saveError: null })
        const seq = ++saveSeq
        settingsApi
          .saveSettings(next)
          .then(() => {
            if (seq === saveSeq) set({ saveError: null })
          })
          .catch((error: unknown) => {
            if (seq === saveSeq) set({ saveError: `保存设置失败：${describe(error)}` })
          })
      },

      resetForTest: () => {
        saveSeq++
        set({ settings: DEFAULT_SETTINGS, remoteRaw: null, loaded: false, loadError: null, saveError: null })
      },

    }),
    {
      name: 'wem-settings-cache',
      partialize: (s) => ({ settings: s.settings }),
    },
  ),
)
