import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { BlockType } from '@/types/blockType'
import type { DropTarget } from './drag'

// ─── Block Actions ───

/** 文本块键盘/交互操作 */
export type BlockAction =
  | { type: 'split' }
  | { type: 'delete'; blockId: string }
  | { type: 'merge-with-previous'; blockId: string }
  | { type: 'merge-with-next'; blockId: string }
  | { type: 'focus-previous'; blockId: string }
  | { type: 'focus-next'; blockId: string }
  /**
   * Markdown 快捷键 / 斜杠菜单转换块类型（如 `## ` → heading），同时更新内容。
   * `props` 携带类型参数（heading.level / code_block.language / ...）。
   */
  | {
      type: 'convert-block'
      blockId: string
      content: string
      blockType: BlockType
      props?: Record<string, unknown>
    }
  /** 跨块选区删除 */
  | { type: 'delete-range'; blockIds: string[] }
  /** 块拖拽移动：连同子树，放到目标块的前面或后面 */
  | { type: 'move-block'; blockId: string; target: DropTarget }
  /**
   * 块组件改自己：正文、引用、属性。给字符串是改，给 null 是清掉，不给是不动。
   */
  | {
      type: 'update-block'
      blockId: string
      content?: string | null
      ref?: string | null
      props?: Record<string, unknown>
      removeProps?: string[]
    }
  /** 给一个图片块换一张图。文件要先存进文档包，所以由编辑器来做 */
  | { type: 'set-image'; blockId: string; file: File }
  /** 切换 List 的有序/无序类型 */
  | { type: 'toggle-list-type'; blockId: string }
  /** 列表项缩进（Tab）：选中项降到前一项下面（并进或新建子列表）；多选时一起缩 */
  | { type: 'indent-list-item'; blockIds: string[] }
  /** 列表项反缩进（Shift+Tab）：升到外层列表项后面，顶层列表退出列表；多选时一起 */
  | { type: 'outdent-list-item'; blockIds: string[] }
  /** 块上下移动（Ctrl+Shift+↑/↓）：同层换位，嵌套列表的首/尾项挪进兄弟项的子列表 */
  | { type: 'move-block-vertical'; blockId: string; direction: 'up' | 'down' }
  /** 退出列表（空 ListItem 按 Enter）：删除 ListItem，在 List 后创建 Paragraph */
  | { type: 'exit-list'; blockId: string }
  /**
   * 删掉一个空的列表项，光标落到前一块末尾（backward）或后一块开头（forward）。
   * 顶层列表里唯一的一项换成空段落；带着子列表的项往前删是退一级
   */
  | { type: 'delete-list-item'; blockId: string; direction: 'backward' | 'forward' }
  /** 退出代码块（Ctrl/Cmd+Enter）：在代码块后创建 Paragraph */
  | { type: 'exit-code-block'; blockId: string; content: string }
  /** 在指定块后面插入新段落（+ 按钮触发） */
  | { type: 'add-block-after'; blockId: string }
  /** 智能粘贴：内核已经把 Markdown 切成了块（多块） */
  | { type: 'smart-paste'; blockId: string; blocks: BlockNodeView[] }