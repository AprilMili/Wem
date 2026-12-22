import type { ShortcutBinding } from './shortcutBinding'

export const DEFAULT_SHORTCUTS: Record<string, ShortcutBinding> = {
  // ── 行内格式 ──
  'inline.bold': { key: 'b', mod: true },
  'inline.italic': { key: 'i', mod: true },
  'inline.underline': { key: 'u', mod: true },
  'inline.code': { key: 'e', mod: true },
  'inline.highlight': { key: 'h', mod: true, shift: true },
  'inline.inlineMath': { key: 'm', mod: true },
  'inline.clearFormat': { key: '\\', mod: true },

  // ── 块操作 ──
  'block.split': { key: 'Enter' },
  'block.indent': { key: 'Tab' },
  'block.outdent': { key: 'Tab', shift: true },
  'block.moveUp': { key: 'ArrowUp', mod: true, shift: true },
  'block.moveDown': { key: 'ArrowDown', mod: true, shift: true },

  // ── 导航 ──
  'nav.prevBlock': { key: 'ArrowUp' },
  'nav.nextBlock': { key: 'ArrowDown' },
  'nav.prevBlockH': { key: 'ArrowLeft' },
  'nav.nextBlockH': { key: 'ArrowRight' },
}
