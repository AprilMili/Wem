/**
 * 快捷键：默认绑定表加事件匹配。
 *
 * 只有一张固定表，没有自定义绑定：设置里没有改键入口。
 */

import type { ShortcutBinding } from './shortcutBinding'
import { DEFAULT_SHORTCUTS } from './defaults'

// ─── 事件匹配 ────────────────────────────────────────────────

export function matchEvent(e: { key: string; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }, id: string): boolean {
  const binding: ShortcutBinding | undefined = DEFAULT_SHORTCUTS[id]
  if (!binding) return false

  const keyMatch = e.key === binding.key || e.key.toLowerCase() === binding.key.toLowerCase()
  const modMatch = binding.mod ? (e.ctrlKey || e.metaKey) : !e.ctrlKey && !e.metaKey
  const shiftMatch = binding.shift ? e.shiftKey : !e.shiftKey
  const altMatch = binding.alt ? e.altKey : !e.altKey

  return keyMatch && modMatch && shiftMatch && altMatch
}
