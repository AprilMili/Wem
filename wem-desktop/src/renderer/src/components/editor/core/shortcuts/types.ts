// ─── Shortcut 类型定义 ────────────────────────────────────────

export interface ShortcutBinding {
  key: string
  /** Ctrl (Win/Linux) 或 Cmd (Mac) */
  mod?: boolean
  shift?: boolean
  alt?: boolean
}
