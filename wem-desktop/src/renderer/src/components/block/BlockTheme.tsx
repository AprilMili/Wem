/**
 * 块渲染器的主题：只放渲染时要跟着外面走的视觉开关和环境，字号、颜色、间距由 editor.css 的类名管
 * （编辑器和这里是同一套），这里不重复。渲染器自己不读 store，由调用方喂进来。
 */
import { createContext, useContext, type ReactNode } from 'react'
import type { ImageBase } from './imageSource.ts'

export interface BlockTheme {
  /** 代码太长时折行。和笔记里一样跟着设置走 */
  codeWrap: boolean
  /** 图片块的 ref 按什么解析：笔记按文档包取资源，对话按工作台文件夹 */
  imageBase: ImageBase
}

const BlockThemeContext = createContext<BlockTheme>({ codeWrap: false, imageBase: { kind: 'folder', dir: null } })

export function useBlockTheme(): BlockTheme {
  return useContext(BlockThemeContext)
}

export function BlockThemeProvider({ theme, children }: { theme: BlockTheme; children: ReactNode }) {
  return <BlockThemeContext.Provider value={theme}>{children}</BlockThemeContext.Provider>
}
