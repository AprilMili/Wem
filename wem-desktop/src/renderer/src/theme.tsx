/**
 * ThemeProvider — 主题上下文：当前主题、模式偏好、生效的亮暗半边与切换入口。
 *
 * 状态与落盘在 theme/themeStore.ts，写 <html> 属性与变量在 theme/applyTheme.ts；
 * 这里只负责把 store 包成 React context，并监听系统配色变化（mode 为 system 时跟着换）。
 */

import { createContext, useContext, useEffect, useMemo, type ReactNode } from 'react'
import type { Mode, ThemeMode } from '../../shared/themeDocument'
import { useThemeStore } from './theme/themeStore'

export type { ThemeMode } from '../../shared/themeDocument'
/** 实际生效的那一半：system 模式按系统偏好落到这里 */
export type ResolvedTheme = Mode

interface ThemeContextValue {
  /** 当前主题的 id（内置是 wem） */
  themeId: string
  mode: ThemeMode
  resolved: ResolvedTheme
  setMode(mode: ThemeMode): void
}

const ThemeContext = createContext<ThemeContextValue | null>(null)

export function ThemeProvider({ children }: { children: ReactNode }) {
  const themeId = useThemeStore((state) => state.id)
  const mode = useThemeStore((state) => state.mode)
  const resolved = useThemeStore((state) => state.resolved)
  const setMode = useThemeStore((state) => state.setMode)

  useEffect(() => {
    const query = window.matchMedia('(prefers-color-scheme: dark)')
    const handler = (): void => useThemeStore.getState().syncSystem()
    query.addEventListener('change', handler)
    return () => query.removeEventListener('change', handler)
  }, [])

  const value = useMemo(() => ({ themeId, mode, resolved, setMode }), [themeId, mode, resolved, setMode])

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>
}

export function useTheme(): ThemeContextValue {
  const ctx = useContext(ThemeContext)
  if (!ctx) throw new Error('useTheme must be used within ThemeProvider')
  return ctx
}