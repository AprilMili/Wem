/**
 * 编辑器的命令：一个用户意图对应一个函数。
 *
 * 每个命令都是同步的。按下键的那一下就读光标、改本地的树，界面立刻是改完的样子；
 * 落盘通过 ctx.commit 排进队列，按顺序发给后端并带上版本号。后端只做校验和落盘，
 * 不替用户改数据，所以本地的树和落盘的树一致，不需要等回包再整篇重拉。
 *
 * 块的 ID 由前端按协议的格式生成，乐观更新时放进树里的块就是最终的那个块。
 */
import type { BlockChange } from '@/api/generated/BlockChange'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import type { Position } from '@/api/generated/Position'
import type { BlockType } from '@/types/blockType'
import * as api from '@/api/knowledge'
import {
  findBlockById,
  findNextBlock,
  findPrevBlock,
  flattenTree,
  insertAfter,
  insertAsLastChild,
  insertBefore,
  moveSubtree,
  parentOf,
  placeNode,
  removeBlock,
  removeBlocks,
  replaceBlockInTree,
  updateBlockInTree,
  type BlockPatch,
} from './BlockOperations'
import { canHold, cloneSubtree, makeNode } from './node'
import { planListItemDelete } from './listItemDelete'
import { planBlockMove, type BlockMoveDirection } from './blockMove'
import { planListItemIndent, planListItemOutdent } from './listIndent'
import {
  getCursorPosition,
  syncBlockContent,
  splitContentAtCursor,
  findEditable,
} from './SelectionManager'

/** 命令执行时要用到的东西。 */
export interface CommandContext {
  workspace: string
  documentId: string
  getTree: () => BlockNodeView[]
  setTreeSync: (updater: (prev: BlockNodeView[]) => BlockNodeView[]) => void
  /** 丢掉一个块还没发出去的正文保存。块要被删掉的时候用。 */
  cancelPendingSave: (blockId: string) => void
  /**
   * 取走一个块还没发出去的正文。命令要自己写这个块的正文时先调它：交回的不是 null，
   * 后端就还没有这份正文，命令写的必须发出去，不能因为和树里的一样就省掉。
   */
  takePendingSave: (blockId: string) => string | null
  /** 把一个块还没发出去的正文先发出去。块要被挪动、属性要被改的时候用。 */
  flushPendingSave: (blockId: string) => void
  /**
   * 把一步落盘排进队列。按调用的先后顺序执行，每一步带上前一步交回的版本号。
   * 界面不靠它更新，失败由编辑器统一处理。
   */
  commit: (label: string, send: (version: string | null) => Promise<DocumentSnapshot>) => void
  /**
   * 把光标放到某一块的某个偏移。类型刚换、块刚新建时要等一帧（soon），DOM 才在；
   * 并块这类正文已经同步进 DOM 的马上放。命令不直接碰光标，测试才能记下落点
   */
  focus: (blockId: string, offset: number, options?: { soon?: boolean }) => void
}

// ─── 参数 ────────────────────────────────────────────────────────

export interface ConvertParams {
  blockId: string
  content: string
  blockType: BlockType
  /** 新类型的属性。换了类型，旧类型的属性不保留。 */
  props?: Record<string, unknown>
}

export interface UpdateBlockParams {
  blockId: string
  /** 给字符串是改，给 null 是清掉，不给是不动。 */
  content?: string | null
  /** 给字符串是改，给 null 是清掉，不给是不动。 */
  ref?: string | null
  /** 设进去的属性，同名覆盖。 */
  props?: Record<string, unknown>
  /** 删掉的属性。 */
  removeProps?: string[]
}

export interface MoveParams {
  blockId: string
  /** 放到目标块的前面还是后面，和它做兄弟。 */
  target: { blockId: string; position: 'before' | 'after' }
}

// ─── 发给后端 ────────────────────────────────────────────────────

function sendUpdate(ctx: CommandContext, blockId: string, change: BlockChange): void {
  ctx.commit(`update:${blockId}`, (version) =>
    api.updateBlock(ctx.workspace, ctx.documentId, blockId, change, version),
  )
}

function sendInsert(ctx: CommandContext, at: Position, block: BlockNodeView): void {
  ctx.commit(`insert:${block.id}`, (version) =>
    api.insertBlock(ctx.workspace, ctx.documentId, at, block, version),
  )
}

function sendMove(ctx: CommandContext, blockId: string, to: Position): void {
  ctx.commit(`move:${blockId}`, (version) =>
    api.moveBlock(ctx.workspace, ctx.documentId, blockId, to, version),
  )
}

function sendDelete(ctx: CommandContext, blockId: string): void {
  ctx.commit(`delete:${blockId}`, (version) =>
    api.deleteBlock(ctx.workspace, ctx.documentId, blockId, version),
  )
}

/** 要删掉一个块时，该发给后端的那个 ID：它是列表里唯一的一项时，空列表跟着一起删。 */
function goneWithList(tree: BlockNodeView[], blockId: string): string {
  const parent = parentOf(tree, blockId)
  return parent?.type === 'list' && parent.children.length === 1 ? parent.id : blockId
}

/** 一个块现在占的位置：排在前一个兄弟之后；它排在最前时是后一个兄弟之前。 */
function slotOf(tree: BlockNodeView[], blockId: string): Position {
  const parent = parentOf(tree, blockId)
  const siblings = parent?.children ?? tree
  const index = siblings.findIndex((sibling) => sibling.id === blockId)
  const parentId = parent?.id
  const previous = index > 0 ? siblings[index - 1] : undefined
  if (previous) return { parent: parentId, after: previous.id }
  const next = siblings[index + 1]
  if (next) return { parent: parentId, before: next.id }
  return { parent: parentId }
}

/** 刚删过一批块，把因此空掉的列表删掉。before 是删之前的树。 */
function dropEmptyLists(ctx: CommandContext, before: BlockNodeView[]): void {
  for (const list of flattenTree(before)) {
    if (list.type !== 'list' || list.children.length === 0) continue
    const still = findBlockById(ctx.getTree(), list.id)
    if (still && still.children.length === 0) {
      ctx.setTreeSync((prev) => removeBlock(prev, list.id))
      sendDelete(ctx, list.id)
    }
  }
}


// ─── 回车 ────────────────────────────────────────────────────────

/**
 * 在光标处把块分成两个。当前块留前半段，新块是它的下一个兄弟，装后半段。
 *
 * 标题是叶子，不装子块，所以标题里按回车，新块是它下面的一个段落。
 * 空的列表项里按回车是结束列表：列表后面起一个段落。
 */
export function executeSplit(ctx: CommandContext): void {
  const cursor = getCursorPosition()
  if (!cursor) return
  const { blockId, offset } = cursor

  const tree = ctx.getTree()
  const block = findBlockById(tree, blockId)
  if (!block) return

  const editable = findEditable(blockId)
  const { before, after } = editable
    ? splitContentAtCursor(editable)
    : { before: block.content ?? '', after: '' }

  const parent = parentOf(tree, blockId)?.id

  if (block.type === 'list_item' && before.length === 0 && after.length === 0) {
    executeExitList(ctx, blockId)
    return
  }

  // 光标在标题的开头：标题不动，在它上面起一个空段落
  if (block.type === 'heading' && offset === 0 && after.length > 0) {
    const paragraph = makeNode('paragraph', { content: '' })
    ctx.setTreeSync((prev) => insertBefore(prev, blockId, paragraph))
    sendInsert(ctx, { parent, before: blockId }, paragraph)
    ctx.focus(paragraph.id, 0, { soon: true })
    return
  }

  // 这一块的正文由这里写：待发的那份取走，后端有没有它就看取没取到
  const unsent = ctx.takePendingSave(blockId) !== null
  const type = block.type === 'heading' ? 'paragraph' : block.type
  // 同类的块带上原来的属性。新的列表项不打勾
  const props: Record<string, unknown> = type === block.type ? { ...block.props } : {}
  if (type === 'list_item') delete props.checked
  const fresh = makeNode(type, { content: after, props })

  ctx.setTreeSync((prev) =>
    insertAfter(updateBlockInTree(prev, blockId, { content: before }), blockId, fresh),
  )
  syncBlockContent(blockId, before)
  if (unsent || before !== (block.content ?? '')) sendUpdate(ctx, blockId, { content: before })
  sendInsert(ctx, { parent, after: blockId }, fresh)
  ctx.focus(fresh.id, 0, { soon: true })
}

/**
 * 结束列表：删掉这一项，在列表后面起一个段落，光标落在段落里。
 * 这一项是列表里唯一的一项时，整个列表一起删，段落顶替列表原来的位置。
 */
export function executeExitList(ctx: CommandContext, blockId: string): void {
  const tree = ctx.getTree()
  const item = findBlockById(tree, blockId)
  if (!item || item.type !== 'list_item') return
  const list = parentOf(tree, blockId)
  if (!list || list.type !== 'list') return

  ctx.cancelPendingSave(blockId)
  const gone = goneWithList(tree, blockId)
  const at = slotOf(tree, list.id)
  const text = item.content ?? ''
  const paragraph = makeNode('paragraph', { content: text })

  ctx.setTreeSync((prev) => placeNode(removeBlock(prev, gone), paragraph, at) ?? prev)
  // 段落要排在列表后面，所以先插段落、后删列表，锚点才在
  sendInsert(ctx, at, paragraph)
  sendDelete(ctx, gone)
  ctx.focus(paragraph.id, text.length, { soon: true })
}

// ─── 删除 ────────────────────────────────────────────────────────

/** 删掉一个块，光标落到前一块的末尾（前面没有块就落到后一块的开头）。文档里只剩它一个时不删。 */
export function executeDelete(ctx: CommandContext, blockId: string): void {
  const tree = ctx.getTree()
  if (flattenTree(tree).length <= 1 || !findBlockById(tree, blockId)) return

  const previous = findPrevBlock(tree, blockId)
  const next = findNextBlock(tree, blockId)
  const gone = goneWithList(tree, blockId)
  ctx.cancelPendingSave(blockId)
  ctx.setTreeSync((prev) => removeBlock(prev, gone))
  sendDelete(ctx, gone)
  if (previous && previous.id !== gone) {
    ctx.focus(previous.id, (previous.content ?? '').length, { soon: true })
  } else if (next && next.id !== gone) {
    ctx.focus(next.id, 0, { soon: true })
  }
}

/** 删掉一个空的列表项。删哪块、光标落哪由 planListItemDelete 定，那里有四种情形的说明 */
export function executeDeleteListItem(ctx: CommandContext, blockId: string, direction: 'backward' | 'forward'): void {
  const plan = planListItemDelete(ctx.getTree(), blockId, direction)
  if (plan.kind === 'outdent') return executeOutdentListItem(ctx, [blockId])
  if (plan.kind === 'exit-list') return executeExitList(ctx, blockId)
  const gone = plan.gone
  ctx.cancelPendingSave(blockId)
  ctx.setTreeSync((prev) => removeBlock(prev, gone))
  sendDelete(ctx, gone)
  if (plan.cursor) ctx.focus(plan.cursor.blockId, plan.cursor.offset, { soon: true })
}

/** 删掉跨块选区里的块。选区里既有父块又有它的子块时，只删父块。 */
export function executeDeleteRange(ctx: CommandContext, blockIds: string[]): void {
  if (blockIds.length === 0) return
  const tree = ctx.getTree()
  const flat = flattenTree(tree)
  // 至少留一个块
  if (blockIds.length >= flat.length) return

  const chosen = new Set(blockIds)
  const outermost = blockIds.filter((id) => {
    for (let node = parentOf(tree, id); node; node = parentOf(tree, node.id)) {
      if (chosen.has(node.id)) return false
    }
    return true
  })

  const first = flat.findIndex((block) => block.id === outermost[0])
  const before = first > 0 ? flat[first - 1] : null

  for (const id of blockIds) ctx.cancelPendingSave(id)
  ctx.setTreeSync((prev) => removeBlocks(prev, new Set(outermost)))
  for (const id of outermost) sendDelete(ctx, id)
  dropEmptyLists(ctx, tree)

  const still = before && findBlockById(ctx.getTree(), before.id)
  if (still) ctx.focus(still.id, (still.content ?? '').length, { soon: true })
}

// ─── 退格和 Delete：把两个块并成一个 ──────────────────────────────

// 正文能直接拼在一起的块。blockquote 自己没有正文，不在此列
const MERGEABLE: ReadonlySet<string> = new Set(['paragraph', 'heading', 'list_item', 'callout'])

/**
 * 把当前块并进前一个块，光标停在拼接处。前一个块不是文本块时只把光标移过去。
 * 当前块带着子块（列表项下面的子列表）时，子块挪到前一块那里：装得下就当它的子块，
 * 装不下就排它后面，不能跟着当前块一起删掉。
 */
export function executeMerge(ctx: CommandContext, blockId: string): void {
  const tree = ctx.getTree()
  const block = findBlockById(tree, blockId)
  if (!block) return
  const previous = findPrevBlock(tree, blockId)
  if (!previous) return

  if (!MERGEABLE.has(previous.type)) {
    ctx.focus(previous.id, (previous.content ?? '').length)
    return
  }

  const merged = (previous.content ?? '') + (block.content ?? '')
  const point = (previous.content ?? '').length
  const gone = goneWithList(tree, blockId)

  ctx.cancelPendingSave(previous.id)
  ctx.cancelPendingSave(blockId)
  let anchor = previous.id
  for (const child of block.children) {
    if (canHold(previous, child.type)) {
      ctx.setTreeSync((prev) => insertAsLastChild(prev, previous.id, child))
      sendInsert(ctx, { parent: previous.id }, child)
    } else {
      ctx.setTreeSync((prev) => insertAfter(prev, anchor, child))
      sendInsert(ctx, { parent: parentOf(tree, previous.id)?.id, after: anchor }, child)
      anchor = child.id
    }
  }
  ctx.setTreeSync((prev) =>
    removeBlock(updateBlockInTree(prev, previous.id, { content: merged }), gone),
  )
  syncBlockContent(previous.id, merged)
  sendUpdate(ctx, previous.id, { content: merged })
  sendDelete(ctx, gone)
  ctx.focus(previous.id, point)
}

/** 把下一个块并进当前块。下一个块带子块时不并，免得子块被丢。 */
export function executeMergeNext(ctx: CommandContext, blockId: string): void {
  const tree = ctx.getTree()
  const block = findBlockById(tree, blockId)
  if (!block) return
  const next = findNextBlock(tree, blockId)
  if (!next || next.children.length > 0 || !MERGEABLE.has(next.type)) return

  const merged = (block.content ?? '') + (next.content ?? '')
  const point = (block.content ?? '').length
  const gone = goneWithList(tree, next.id)

  ctx.cancelPendingSave(blockId)
  ctx.cancelPendingSave(next.id)
  ctx.setTreeSync((prev) =>
    removeBlock(updateBlockInTree(prev, blockId, { content: merged }), gone),
  )
  syncBlockContent(blockId, merged)
  sendUpdate(ctx, blockId, { content: merged })
  sendDelete(ctx, gone)
  ctx.focus(blockId, point)
}

// ─── 光标上下移动 ────────────────────────────────────────────────

export function executeFocusPrevious(ctx: CommandContext, blockId: string): void {
  const previous = findPrevBlock(ctx.getTree(), blockId)
  if (previous) ctx.focus(previous.id, (previous.content ?? '').length)
}

export function executeFocusNext(ctx: CommandContext, blockId: string): void {
  const next = findNextBlock(ctx.getTree(), blockId)
  if (next) ctx.focus(next.id, 0)
}

// ─── 改类型和属性 ────────────────────────────────────────────────

/**
 * 换一个块的类型。Markdown 快捷输入和斜杠菜单走这里。
 *
 * 换成列表：这一块变成列表，正文放进它唯一的列表项。
 * 换成分割线：分割线不能输入，紧跟一个空段落接着写。
 * 其余：类型、正文、属性一起换，旧类型的属性不保留。
 */
export function executeConvertBlock(ctx: CommandContext, params: ConvertParams): void {
  const tree = ctx.getTree()
  const block = findBlockById(tree, params.blockId)
  if (!block) return

  // 新类型装不下现有的子块时不转
  const firstChild = block.children[0]
  if (firstChild && !canHold({ ...block, type: params.blockType }, firstChild.type)) return

  ctx.cancelPendingSave(params.blockId)
  const at = slotOf(tree, block.id)

  if (params.blockType === 'list') {
    const props = { ordered: params.props?.ordered === true }
    const itemProps = typeof params.props?.checked === 'boolean' ? { checked: params.props.checked } : {}
    const item = makeNode('list_item', { content: params.content, props: itemProps })
    const list: BlockNodeView = { id: block.id, type: 'list', props, children: [item] }
    ctx.setTreeSync((prev) => replaceBlockInTree(prev, block.id, list))
    sendUpdate(ctx, block.id, {
      block_type: 'list',
      content: null,
      set_props: props,
      remove_props: Object.keys(block.props).filter((key) => !(key in props)),
    })
    sendInsert(ctx, { parent: block.id }, item)
    ctx.focus(item.id, params.content.length, { soon: true })
    return
  }

  if (params.blockType === 'thematic_break') {
    const paragraph = makeNode('paragraph', { content: '' })
    const rule: BlockNodeView = { id: block.id, type: 'thematic_break', props: {}, children: [] }
    ctx.setTreeSync((prev) => insertAfter(replaceBlockInTree(prev, block.id, rule), block.id, paragraph))
    sendUpdate(ctx, block.id, {
      block_type: 'thematic_break',
      content: null,
      set_props: {},
      remove_props: Object.keys(block.props),
    })
    sendInsert(ctx, { parent: at.parent, after: block.id }, paragraph)
    ctx.focus(paragraph.id, 0, { soon: true })
    return
  }

  const props = params.props ?? {}
  ctx.setTreeSync((prev) =>
    updateBlockInTree(prev, block.id, {
      type: params.blockType,
      content: params.content,
      props,
    }),
  )
  sendUpdate(ctx, block.id, {
    block_type: params.blockType,
    content: params.content,
    set_props: props,
    remove_props: Object.keys(block.props).filter((key) => !(key in props)),
  })
  ctx.focus(block.id, params.content.length, { soon: true })
}

/**
 * 改一个块的正文、引用或属性。块组件改自己的时候走这里，不直接调接口：
 * 界面先改，落盘排进同一个队列。
 */
export function executeUpdateBlock(ctx: CommandContext, params: UpdateBlockParams): void {
  const tree = ctx.getTree()
  const block = findBlockById(tree, params.blockId)
  if (!block) return

  const patch: BlockPatch = {}
  const change: BlockChange = {}

  // 键可能带着值 undefined 过来，那是不动；给了 null 才是清掉
  if (params.content !== undefined) {
    patch.content = params.content ?? undefined
    change.content = params.content
  }
  if (params.ref !== undefined) {
    patch.ref = params.ref ?? undefined
    change.reference = params.ref
  }
  if (params.props) {
    patch.props = { ...block.props, ...params.props }
    change.set_props = params.props
  }
  if (params.removeProps && params.removeProps.length > 0) {
    const removed = new Set(params.removeProps)
    patch.props = Object.fromEntries(
      Object.entries(patch.props ?? block.props).filter(([key]) => !removed.has(key)),
    )
    change.remove_props = params.removeProps
  }
  ctx.flushPendingSave(params.blockId)
  ctx.setTreeSync((prev) => updateBlockInTree(prev, params.blockId, patch))
  sendUpdate(ctx, params.blockId, change)
}

/** 切换列表的有序和无序。 */
export function executeToggleListType(ctx: CommandContext, blockId: string): void {
  const block = findBlockById(ctx.getTree(), blockId)
  if (!block || block.type !== 'list') return
  executeUpdateBlock(ctx, { blockId, props: { ordered: block.props.ordered !== true } })
}

// ─── 移动 ────────────────────────────────────────────────────────

/** 拖拽：把一个块连同子树放到目标块的前面或后面，和它做兄弟。放不了就不动。 */
export function executeMove(ctx: CommandContext, params: MoveParams): void {
  const tree = ctx.getTree()
  const { blockId, target } = params
  if (blockId === target.blockId) return

  const parent = parentOf(tree, target.blockId)?.id
  const to: Position =
    target.position === 'before'
      ? { parent, before: target.blockId }
      : { parent, after: target.blockId }

  const next = moveSubtree(tree, blockId, to)
  if (!next) return

  ctx.flushPendingSave(blockId)
  ctx.setTreeSync(() => next)
  sendMove(ctx, blockId, to)
  ctx.focus(blockId, 0, { soon: true })
}

/**
 * Tab：把选中的列表项降到前一项下面（降进前一项末尾已有的子列表，没有就建一个）。
 * 第一项不缩、选中项不在同一个列表或不相邻也不缩——规则在 planListItemIndent 里。
 * 光标留在这批项的最后一个的文字位置不动。
 */
export function executeIndentListItem(ctx: CommandContext, blockIds: string[]): void {
  const tree = ctx.getTree()
  const plan = planListItemIndent(tree, blockIds)
  if (plan.kind === 'none') return
  const offset = caretOffsetIn(tree, blockIds)
  for (const id of blockIds) ctx.flushPendingSave(id)

  let listId = plan.kind === 'join' ? plan.listId : ''
  if (plan.kind === 'create') {
    const childList = makeNode('list', { props: plan.props })
    listId = childList.id
    ctx.setTreeSync((prev) => insertAsLastChild(prev, plan.previousId, childList))
    sendInsert(ctx, { parent: plan.previousId }, childList)
  }

  for (const id of plan.itemIds) {
    const to: Position = { parent: listId }
    const next = moveSubtree(ctx.getTree(), id, to)
    if (!next) continue
    ctx.setTreeSync(() => next)
    sendMove(ctx, id, to)
  }
  ctx.focus(blockIds[0], offset, { soon: true })
}

/** Shift+Tab：把选中的列表项提到上一层。嵌套的挪到外层列表项后面；顶层列表的退出列表变段落 */
export function executeOutdentListItem(ctx: CommandContext, blockIds: string[]): void {
  const tree = ctx.getTree()
  const plan = planListItemOutdent(tree, blockIds)
  if (plan.kind === 'none') return
  if (plan.kind === 'exit') {
    // 反着来：前面那些先退出列表时，位置还没被后面的项挪动
    for (const id of [...plan.itemIds].reverse()) executeExitList(ctx, id)
    return
  }
  const offset = caretOffsetIn(tree, blockIds)
  let anchor = plan.afterId
  for (const id of plan.itemIds) {
    ctx.flushPendingSave(id)
    const to: Position = { parent: plan.parent, after: anchor }
    const next = moveSubtree(ctx.getTree(), id, to)
    if (!next) continue
    ctx.setTreeSync(() => next)
    sendMove(ctx, id, to)
    anchor = id
  }
  ctx.focus(blockIds[0], offset, { soon: true })
}

/** 光标在这批块里就留在原偏移，不在就落到第一块末尾 */
function caretOffsetIn(tree: BlockNodeView[], blockIds: string[]): number {
  const cursor = getCursorPosition()
  if (cursor && blockIds.includes(cursor.blockId)) return cursor.offset
  return (findBlockById(tree, blockIds[0])?.content ?? '').length
}

/**
 * Ctrl+Shift+↑/↓：把块往上/下挪一位。和同层兄弟换位；嵌套列表的首项往上、尾项往下挪进
 * 外层前/后一个兄弟项的子列表。规则在 planBlockMove 里。光标留在原块的文字位置。
 */
export function executeMoveVertical(ctx: CommandContext, blockId: string, direction: BlockMoveDirection): void {
  const tree = ctx.getTree()
  const offset = caretOffsetIn(tree, [blockId])
  const plan = planBlockMove(tree, blockId, direction)
  if (plan.kind === 'none') return

  if (plan.kind === 'swap') {
    const to: Position = plan.after
      ? { parent: plan.parent, after: plan.anchorId }
      : { parent: plan.parent, before: plan.anchorId }
    const next = moveSubtree(tree, blockId, to)
    if (!next) return
    ctx.flushPendingSave(blockId)
    ctx.setTreeSync(() => next)
    sendMove(ctx, blockId, to)
    ctx.focus(blockId, offset, { soon: true })
    return
  }

  let listId = plan.existingListId
  if (!listId) {
    const childList = makeNode('list', { props: plan.props })
    listId = childList.id
    ctx.setTreeSync((prev) => insertAsLastChild(prev, plan.siblingId, childList))
    sendInsert(ctx, { parent: plan.siblingId }, childList)
  }
  const target = findBlockById(ctx.getTree(), listId)
  let tail = target?.children[target.children.length - 1]?.id
  const head = target?.children[0]?.id
  for (const id of plan.blockIds) {
    ctx.flushPendingSave(id)
    const to: Position =
      plan.position === 'end'
        ? tail
          ? { parent: listId, after: tail }
          : { parent: listId }
        : { parent: listId, before: head }
    const next = moveSubtree(ctx.getTree(), id, to)
    if (!next) continue
    ctx.setTreeSync(() => next)
    sendMove(ctx, id, to)
    tail = id
  }
  // 整个子列表往上/下挪：它的项全搬走了，空壳一起删掉
  const source = plan.sourceListId ? findBlockById(ctx.getTree(), plan.sourceListId) : null
  if (plan.sourceListId && source && source.children.length === 0) {
    ctx.setTreeSync((prev) => removeBlock(prev, plan.sourceListId as string))
    sendDelete(ctx, plan.sourceListId)
  }
  ctx.focus(blockId, offset, { soon: true })
}

// ─── 新建 ────────────────────────────────────────────────────────

/** 在一个块后面加一个空段落，和它做兄弟。块左边的加号走这里。 */
export function executeAddBlockAfter(ctx: CommandContext, afterBlockId: string): void {
  const tree = ctx.getTree()
  if (!findBlockById(tree, afterBlockId)) return
  const parent = parentOf(tree, afterBlockId)?.id
  const paragraph = makeNode('paragraph', { content: '' })
  ctx.setTreeSync((prev) => insertAfter(prev, afterBlockId, paragraph))
  sendInsert(ctx, { parent, after: afterBlockId }, paragraph)
  ctx.focus(paragraph.id, 0, { soon: true })
}

/** 代码块里按 Ctrl+Enter：存下现在的内容，在代码块后面起一个段落。 */
export function executeExitCodeBlock(ctx: CommandContext, blockId: string, content: string): void {
  const block = findBlockById(ctx.getTree(), blockId)
  if (!block || block.type !== 'code_block') return
  const unsent = ctx.takePendingSave(blockId) !== null
  if (unsent || content !== (block.content ?? '')) {
    ctx.setTreeSync((prev) => updateBlockInTree(prev, blockId, { content }))
    sendUpdate(ctx, blockId, { content })
  }
  executeAddBlockAfter(ctx, blockId)
}

/** 复制一个块连同子块，新的排在它后面。 */
export function executeDuplicate(ctx: CommandContext, blockId: string): void {
  const tree = ctx.getTree()
  const block = findBlockById(tree, blockId)
  if (!block) return
  const parent = parentOf(tree, blockId)?.id
  const copy = cloneSubtree(block)
  ctx.setTreeSync((prev) => insertAfter(prev, blockId, copy))
  sendInsert(ctx, { parent, after: blockId }, copy)
}
