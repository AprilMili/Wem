/**
 * 两棵树共用的键盘与选中状态：roving tabindex、上下移动、展开折叠、类型查找。
 *
 * 选区记在 hook 自己身上；行从树里消失（折叠、删除）时 tab 停靠位自动落回第一行，
 * 不额外改 state。行内输入框开着时整棵树的键盘让位给它（输入框自己管 Enter / Esc / 失焦）。
 */

import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type RefObject } from 'react'
import { resolveTabStopId, treeKeyboardAction, type TreeKeyAction, type TreeNavRow } from './treeKeyboard'
import { TYPEAHEAD_RESET_MS, typeaheadTarget } from './treeTypeahead'

export function focusTreeRow(container: RefObject<HTMLElement | null>, id: string): boolean {
  const root = container.current
  if (root === null) return false
  const target = [...root.querySelectorAll<HTMLElement>('[data-tree-row-id]')].find(
    (element) => element.dataset['treeRowId'] === id,
  )
  if (target === undefined) return false
  target.focus({ preventScroll: false })
  return true
}

export interface UseTreeKeyboardOptions {
  rows: readonly TreeNavRow[]
  container: RefObject<HTMLElement | null>
  /** 行内正在编辑（新建/改名）：树的快捷键不抢输入框的键 */
  editing: boolean
  onToggle(id: string, expand?: boolean): void
  onRename(id: string): void
  onDelete(id: string): void
}

export interface TreeKeyboardState {
  selectedId: string | null
  setSelectedId(id: string | null): void
  onKeyDown(event: KeyboardEvent<HTMLElement>): void
}

export function useTreeKeyboard({
  rows,
  container,
  editing,
  onToggle,
  onRename,
  onDelete,
}: UseTreeKeyboardOptions): TreeKeyboardState {
  const [selected, setSelected] = useState<string | null>(null)
  const tabStopId = resolveTabStopId(rows, selected)
  const rowsRef = useRef(rows)
  rowsRef.current = rows
  const tabStopRef = useRef(tabStopId)
  tabStopRef.current = tabStopId
  const prefixRef = useRef('')
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  useEffect(
    () => () => {
      if (timerRef.current !== null) clearTimeout(timerRef.current)
    },
    [],
  )

  const setSelectedId = useCallback((id: string | null): void => {
    setSelected(id)
  }, [])

  const applyAction = useCallback(
    (action: TreeKeyAction): void => {
      switch (action.type) {
        case 'select':
          setSelected(action.id)
          focusTreeRow(container, action.id)
          return
        case 'toggle':
          onToggle(action.id, action.expand)
          return
        case 'rename':
          onRename(action.id)
          return
        case 'delete':
          onDelete(action.id)
          return
      }
    },
    [container, onDelete, onRename, onToggle],
  )

  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>): void => {
      if (editing) return
      const target = event.target as HTMLElement | null
      if (
        target !== null &&
        (target instanceof HTMLInputElement ||
          target instanceof HTMLTextAreaElement ||
          target.isContentEditable)
      ) {
        return
      }
      if (event.ctrlKey || event.metaKey || event.altKey) return
      const printable = event.key.length === 1 && event.key.trim() !== ''
      if (printable) {
        prefixRef.current += event.key
        if (timerRef.current !== null) clearTimeout(timerRef.current)
        timerRef.current = setTimeout(() => {
          prefixRef.current = ''
          timerRef.current = null
        }, TYPEAHEAD_RESET_MS)
        const currentRows = rowsRef.current
        const names = currentRows.map((row) => row.name)
        const currentIndex = currentRows.findIndex((row) => row.id === tabStopRef.current)
        const targetIndex = typeaheadTarget(names, currentIndex, prefixRef.current)
        const targetRow = targetIndex >= 0 ? currentRows[targetIndex] : undefined
        if (targetRow !== undefined) {
          event.preventDefault()
          setSelected(targetRow.id)
          focusTreeRow(container, targetRow.id)
        }
        return
      }
      const action = treeKeyboardAction(rowsRef.current, tabStopRef.current, event.key)
      if (action === null) return
      event.preventDefault()
      applyAction(action)
    },
    [applyAction, container, editing],
  )

  return { selectedId: tabStopId, setSelectedId, onKeyDown }
}