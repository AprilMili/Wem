// ─── ShortcutBinding：一个快捷键的键与修饰键 ──────────────────

export interface ShortcutBinding {
  key: string
  /** Ctrl (Win/Linux) 或 Cmd (Mac) */
  mod?: boolean
  shift?: boolean
  alt?: boolean
}