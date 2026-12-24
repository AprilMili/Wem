/**
 * 主题状态：当前主题 id + 模式（system / light / dark），落到 desktop-config.json。
 *
 * 初始值走 preload 的同步 bootstrap（首屏脚本用的是同一份），所以首帧之后不会再闪一下。
 * 切换是同步的：先写 <html> 的属性与变量，再通知 React；持久化异步写主进程，失败只记日志——
 * 界面已经按用户选的那套画出来了，存没存上是下一次启动的事。
 */

import { create } from 'zustand'
import { wemBridge } from '@/api/wemBridge'
import {
  BUILTIN_THEME_ID,
  normalizeThemeSetting,
  resolveMode,
  validateTheme,
  type Mode,
  type ThemeDocument,
  type ThemeIssue,
  type ThemeMode,
  type ThemeSetting,
} from '../../../shared/themeDocument'
import { applyTheme } from './applyTheme'

interface ThemeStore {
  /** 当前主题的 id */
  id: string
  /** 用户选的模式偏好：system 跟着系统配色 */
  mode: ThemeMode
  /** 实际生效的亮暗半边 */
  resolved: Mode
  /** 文件主题的文档；内置 wem 是 null（数值在 tokens.css） */
  document: ThemeDocument | null
  /** 最近一次校验失败的报告；校验通过清空 */
  issues: ThemeIssue[]
  setMode(mode: ThemeMode): void
  /** 系统配色变了：只有 mode === 'system' 才重算 resolved */
  syncSystem(): void
  /** 加载一份主题（原文或已解析对象）：校验不过只记 issues，当前主题不动 */
  loadDocument(raw: unknown): boolean
  /** 测试用：回到初始状态 */
  resetForTest(): void
}

function systemPrefersDark(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-color-scheme: dark)').matches
  )
}

/** 首屏引导：Electron 里走 preload 的同步通道；纯浏览器（自测台）按跟随系统 */
function readBootstrap(): ThemeSetting {
  const bridge = wemBridge()
  if (bridge === null) return { id: BUILTIN_THEME_ID, mode: 'system' }
  try {
    return normalizeThemeSetting(bridge.theme.bootstrap())
  } catch (error) {
    console.warn('[theme] 首屏引导读取失败，按跟随系统处理：', error)
    return { id: BUILTIN_THEME_ID, mode: 'system' }
  }
}

const initial = readBootstrap()
const initialResolved = resolveMode(initial.mode, systemPrefersDark())
// 页面 <head> 的首屏脚本已经挂过一遍属性；这里按同一份 bootstrap 再落一次，保证 React 起的是一致的状态
applyTheme(initial.id, initialResolved, null)

function persist(setting: ThemeSetting): void {
  const bridge = wemBridge()
  if (bridge === null) return
  bridge.theme.write(setting).catch((error: unknown) => {
    console.warn('[theme] 主题设置保存失败：', error)
  })
}

export const useThemeStore = create<ThemeStore>()((set, get) => ({
  id: initial.id,
  mode: initial.mode,
  resolved: initialResolved,
  document: null,
  issues: [],

  setMode: (mode) => {
    const state = get()
    const resolved = resolveMode(mode, systemPrefersDark())
    applyTheme(state.id, resolved, state.document)
    set({ mode, resolved, issues: [] })
    persist({ id: state.id, mode })
  },

  syncSystem: () => {
    const state = get()
    if (state.mode !== 'system') return
    const resolved = resolveMode('system', systemPrefersDark())
    if (resolved === state.resolved) return
    applyTheme(state.id, resolved, state.document)
    set({ resolved })
  },

  loadDocument: (raw) => {
    const result = validateTheme(raw)
    if (!result.ok) {
      set({ issues: result.issues })
      return false
    }
    const state = get()
    const resolved = resolveMode(state.mode, systemPrefersDark())
    applyTheme(result.document.id, resolved, result.document)
    set({ id: result.document.id, resolved, document: result.document, issues: [] })
    persist({ id: result.document.id, mode: state.mode })
    return true
  },

  resetForTest: () => {
    const setting = { id: BUILTIN_THEME_ID, mode: 'system' as const }
    const resolved = resolveMode(setting.mode, false)
    set({ id: setting.id, mode: setting.mode, resolved, document: null, issues: [] })
  },
}))