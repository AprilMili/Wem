/**
 * fileEditorStore — 每个打开着的文件一份编辑会话
 *
 * 草稿放在 store 而不是组件里：切换标签会卸载组件，没保存的改动不能跟着丢。
 * 版本事实只有一条：baseVersion 是磁盘上哪一份的指纹，保存时交回，成功后换成新的。
 */

import { create } from 'zustand'

export interface FileEditorSession {
  /** 读到 / 保存成功时的内容指纹；null = 磁盘上没有这个文件，下一次保存就是新建 */
  baseVersion: string | null
  /** 磁盘上对应 baseVersion 的正文 */
  saved: string
  /** 编辑器里的正文 */
  draft: string
  saving: boolean
  /** 保存撞上版本不符：磁盘上那一份的现状 */
  conflict: { currentVersion: string | null; disk: string } | null
  /** 最近一次保存失败的原因 */
  error: string | null
}

interface FileEditorStore {
  sessions: Record<string, FileEditorSession>
  loaded(path: string, file: { content: string; version: string | null }): void
  edit(path: string, draft: string): void
  saving(path: string): void
  saved(path: string, version: string | null): void
  conflicted(path: string, conflict: { currentVersion: string | null; disk: string }): void
  failed(path: string, message: string): void
  forget(path: string): void
}

export function isDirty(session: FileEditorSession | undefined): boolean {
  return session !== undefined && session.draft !== session.saved
}

function patch(sessions: Record<string, FileEditorSession>, path: string, change: Partial<FileEditorSession>) {
  const current = sessions[path]
  if (current === undefined) return sessions
  return { ...sessions, [path]: { ...current, ...change } }
}

export const useFileEditorStore = create<FileEditorStore>()((set) => ({
  sessions: {},

  loaded: (path, file) =>
    set((state) => ({
      sessions: {
        ...state.sessions,
        [path]: {
          baseVersion: file.version,
          saved: file.content,
          draft: file.content,
          saving: false,
          conflict: null,
          error: null,
        },
      },
    })),
  edit: (path, draft) => set((state) => ({ sessions: patch(state.sessions, path, { draft }) })),
  saving: (path) => set((state) => ({ sessions: patch(state.sessions, path, { saving: true, error: null }) })),
  saved: (path, version) =>
    set((state) => ({
      sessions: patch(state.sessions, path, { baseVersion: version, saved: state.sessions[path]?.draft ?? '', saving: false, conflict: null, error: null }),
    })),
  conflicted: (path, conflict) =>
    set((state) => ({ sessions: patch(state.sessions, path, { conflict, saving: false }) })),
  failed: (path, message) => set((state) => ({ sessions: patch(state.sessions, path, { saving: false, error: message }) })),
  forget: (path) =>
    set((state) => {
      const rest = { ...state.sessions }
      delete rest[path]
      return { sessions: rest }
    }),
}))