/**
 * 树的键盘规则（纯函数）与 roving tabindex：
 * 焦点始终落在行上——全树只有一个 tabIndex=0 的行（选中项；选中项没了落到第一行），
 * 其余都是 -1；上下移、Home/End、左右展开折叠与回父级、Enter、F2、Delete 都从这里算。
 */

export interface TreeNavRow {
  id: string
  parentId: string | null
  name: string
  isFolder: boolean
  expanded: boolean
}

export type TreeKeyAction =
  | { type: 'select'; id: string }
  | { type: 'toggle'; id: string; expand?: boolean }
  | { type: 'rename'; id: string }
  | { type: 'delete'; id: string }

/** 这一行拿不拿 tabIndex=0：选中项还在就是它，否则第一行；空树没有 */
export function resolveTabStopId(rows: readonly TreeNavRow[], selectedId: string | null): string | null {
  if (rows.length === 0) return null
  if (selectedId !== null && rows.some((row) => row.id === selectedId)) return selectedId
  return rows[0]?.id ?? null
}

export function treeKeyboardAction(
  rows: readonly TreeNavRow[],
  currentId: string | null,
  key: string,
): TreeKeyAction | null {
  if (rows.length === 0) return null
  const currentIndex = currentId === null ? -1 : rows.findIndex((row) => row.id === currentId)
  if (key === 'Home') {
    const first = rows[0]
    return first === undefined ? null : { type: 'select', id: first.id }
  }
  if (key === 'End') {
    const last = rows[rows.length - 1]
    return last === undefined ? null : { type: 'select', id: last.id }
  }
  if (key === 'ArrowDown') {
    if (currentIndex < 0) {
      const first = rows[0]
      return first === undefined ? null : { type: 'select', id: first.id }
    }
    const next = rows[currentIndex + 1]
    return next === undefined ? null : { type: 'select', id: next.id }
  }
  if (key === 'ArrowUp') {
    if (currentIndex < 0) {
      const first = rows[0]
      return first === undefined ? null : { type: 'select', id: first.id }
    }
    const previous = rows[currentIndex - 1]
    return previous === undefined ? null : { type: 'select', id: previous.id }
  }
  const current = currentIndex >= 0 ? rows[currentIndex] : undefined
  if (current === undefined) return null
  if (key === 'ArrowRight') {
    if (!current.isFolder) return null
    if (!current.expanded) return { type: 'toggle', id: current.id, expand: true }
    const child = rows.slice(currentIndex + 1).find((row) => row.parentId === current.id)
    return child === undefined ? null : { type: 'select', id: child.id }
  }
  if (key === 'ArrowLeft') {
    if (current.isFolder && current.expanded) return { type: 'toggle', id: current.id, expand: false }
    if (current.parentId === null || !rows.some((row) => row.id === current.parentId)) return null
    return { type: 'select', id: current.parentId }
  }
  if (key === 'Enter') return { type: 'toggle', id: current.id }
  if (key === 'F2') return { type: 'rename', id: current.id }
  if (key === 'Delete') return { type: 'delete', id: current.id }
  return null
}