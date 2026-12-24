/**
 * 文件树的目录列表：按绝对路径存每个目录的 listing / 时间 / 错误 / 加载中，
 * 根目录与展开的子目录共用一份。读缓存先画、网络回来替换；同一目录并发请求按序号丢弃旧的。
 */

import { useCallback, useRef, useState } from 'react'
import { listDir, type DirectoryListingView } from '@/api/fs'
import { CACHE_KEYS, listCache } from '@/api/listCache'
import { isWithin, sameFolder } from '@/lib/paths'
import type { FileDirState, FileDirStates } from './fileTreeRows'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

function seedRoot(folder: string | null): FileDirStates {
  if (folder === null) return {}
  const cached = listCache.read<DirectoryListingView>(CACHE_KEYS.dir(folder, ''))
  if (cached === null) return {}
  return { [folder]: { listing: cached.value, at: cached.at, error: null, loading: false } }
}

export interface FileListings {
  states: FileDirStates
  loadDir(path: string, preferCache: boolean): Promise<void>
  forgetUnder(path: string): void
}

export function useFileListings(folder: string | null): FileListings {
  const [keyedFor, setKeyedFor] = useState<string | null>(folder)
  const [states, setStates] = useState<FileDirStates>(() => seedRoot(folder))
  if (keyedFor !== folder) {
    setKeyedFor(folder)
    setStates(seedRoot(folder))
  }
  const seqRef = useRef(new Map<string, number>())

  const loadDir = useCallback(
    async (path: string, preferCache: boolean): Promise<void> => {
      if (folder === null) return
      const key = sameFolder(folder, path) ? folder : path
      const cacheKey = CACHE_KEYS.dir(folder, key === folder ? '' : key)
      const cached = preferCache ? listCache.read<DirectoryListingView>(cacheKey) : null
      const seq = (seqRef.current.get(key) ?? 0) + 1
      seqRef.current.set(key, seq)
      setStates((previous) => {
        const state = previous[key]
        const next: FileDirState =
          state?.listing != null
            ? { ...state, loading: true }
            : cached !== null
              ? { listing: cached.value, at: cached.at, error: null, loading: true }
              : { listing: null, at: null, error: state?.error ?? null, loading: true }
        return { ...previous, [key]: next }
      })
      try {
        const next = await listDir(folder, key === folder ? '' : key)
        if (seqRef.current.get(key) !== seq) return
        const at = Date.now()
        setStates((previous) => ({
          ...previous,
          [key]: { listing: next, at, error: null, loading: false },
        }))
        listCache.write(cacheKey, next, at)
      } catch (cause: unknown) {
        if (seqRef.current.get(key) !== seq) return
        setStates((previous) => {
          const state = previous[key]
          return {
            ...previous,
            [key]: {
              listing: state?.listing ?? null,
              at: state?.at ?? null,
              error: describe(cause),
              loading: false,
            },
          }
        })
      }
    },
    [folder],
  )

  const forgetUnder = useCallback(
    (path: string): void => {
      if (folder === null) return
      setStates((previous) => {
        const next: FileDirStates = {}
        for (const [entryKey, state] of Object.entries(previous)) {
          if (entryKey !== folder && (sameFolder(entryKey, path) || isWithin(path, entryKey))) continue
          next[entryKey] = state
        }
        return next
      })
      for (const entryKey of seqRef.current.keys()) {
        if (entryKey !== folder && (sameFolder(entryKey, path) || isWithin(path, entryKey))) {
          seqRef.current.delete(entryKey)
        }
      }
    },
    [folder],
  )

  return { states, loadDir, forgetUnder }
}