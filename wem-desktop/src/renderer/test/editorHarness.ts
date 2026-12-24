/**
 * 编辑器单元测试的两件基础设施：让编辑器源码能在 node --test 里加载的模块钩子，
 * 和一个把每一步都记下来的 CommandContext。
 *
 * 编辑器源码按打包器的规矩写：相对导入不带扩展名，@/ 指到 src/renderer/src，Node 的 ESM 两样都不认，
 * 所以加载之前先挂一对 resolve / load 钩子补上。碰 DOM 的 SelectionManager 和走 WebSocket 的 api/knowledge
 * 换成替身：光标、可编辑元素、待发的正文都由 EditorHarness 提供，命令发给后端的每一步记进 commits。
 *
 * 钩子在模块求值时挂上，只管之后发起的导入。要用它的测试文件静态导入这个文件，
 * 再用 await import() 拿被测模块——静态导入在钩子挂上之前就已经加载完了。
 * 钩子只在本进程生效；node --test 一个文件一个进程，不会串到别的测试里。
 */
import { registerHooks } from 'node:module'
import { fileURLToPath, pathToFileURL } from 'node:url'
import type { BlockChange } from '@/api/generated/BlockChange'
import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
import type { Position } from '@/api/generated/Position'
import type { CommandContext } from '@/components/editor/core/Commands'
import { findBlockById } from '../src/components/editor/core/BlockOperations.ts'

// ─── 模块钩子 ───

const RENDERER_SRC = fileURLToPath(new URL('../src/', import.meta.url))
const PORT_KEY = '__wemEditorHarness'
const SELECTION_MANAGER_URL = 'wem-test://selection-manager'
const KNOWLEDGE_API_URL = 'wem-test://knowledge-api'

const STUB_SOURCES: Record<string, string> = {
  // 光标和可编辑元素在 Harness 里；正文按树的正文在光标处切开（真实实现按 DOM 切，纯文字时一样）
  [SELECTION_MANAGER_URL]: `
const port = () => globalThis.${PORT_KEY}
const EDITABLE = {}
export const getCursorPosition = () => port().cursor
export const findEditable = (blockId) => (port().cursor?.blockId === blockId ? EDITABLE : null)
export const splitContentAtCursor = () => { const p = port(); const text = p.contentOf(p.cursor.blockId); return { before: text.slice(0, p.cursor.offset), after: text.slice(p.cursor.offset) } }
export const syncBlockContent = (blockId, content) => port().synced.push({ blockId, content })
export const focusBlock = (blockId, offset) => port().focus.push({ blockId, offset, soon: true })
`,
  // 每个接口只记下「发的是哪一步」，交回一个空的快照
  [KNOWLEDGE_API_URL]: `
const port = () => globalThis.${PORT_KEY}
const record = (method) => (_workspace, _documentId, ...rest) => { port().record(method, rest); return Promise.resolve({}) }
export const updateBlock = record('updateBlock')
export const insertBlock = record('insertBlock')
export const insertManyBlocks = record('insertManyBlocks')
export const moveBlock = record('moveBlock')
export const deleteBlock = record('deleteBlock')
`,
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    const stub =
      specifier === '@/api/knowledge'
        ? KNOWLEDGE_API_URL
        : specifier.startsWith('.') && /\/SelectionManager$/.test(specifier)
          ? SELECTION_MANAGER_URL
          : null
    if (stub) return { url: stub, shortCircuit: true }
    const aliased = specifier.startsWith('@/') ? pathToFileURL(RENDERER_SRC + specifier.slice(2)).href : specifier
    const located = /\.[a-z]+$/i.test(aliased) ? aliased : `${aliased}.ts`
    return located === specifier ? nextResolve(specifier, context) : nextResolve(located, context)
  },
  load(url, context, nextLoad) {
    const source = STUB_SOURCES[url]
    return source === undefined ? nextLoad(url, context) : { format: 'module', source, shortCircuit: true }
  },
})

// ─── 记录式的命令上下文 ───

/** 排进队列的一步落盘：去掉工作空间、文档和版本号，只剩发给后端的那件事 */
export type SentStep =
  | { method: 'updateBlock'; blockId: string; change: BlockChange }
  | { method: 'insertBlock'; at: Position; block: BlockNodeView }
  | { method: 'insertManyBlocks'; at: Position; blocks: BlockNodeView[] }
  | { method: 'moveBlock'; blockId: string; to: Position }
  | { method: 'deleteBlock'; blockId: string }

export interface CommitRecord {
  label: string
  step: SentStep
}

export interface FocusRecord {
  blockId: string
  offset: number
  /** 命令要求等一帧再放（新块的 DOM 还没画出来） */
  soon: boolean
}

export interface SyncRecord {
  blockId: string
  content: string
}

export class EditorHarness {
  tree: BlockNodeView[]
  cursor: { blockId: string; offset: number } | null
  #commitList: CommitRecord[] = []
  /**
   * 排进了队列、还没发出去的落盘。真实的编辑器把 send 留到前一步交回版本号之后才跑，这里留到
   * 命令跑完、第一次读 commits 的时候再跑：闭包里晚绑定的值（循环变量、之后才改的树）到那时才定，
   * 这类 bug 才进得了网
   */
  #queue: Array<{ label: string; send: (version: string | null) => Promise<DocumentSnapshot> }> = []
  /** 命令要求放的光标 */
  readonly focus: FocusRecord[] = []
  /** 命令直接写进 DOM 的正文 */
  readonly synced: SyncRecord[] = []
  /** 被命令取走的待发正文（takePendingSave），和被丢掉的（cancelPendingSave） */
  readonly taken: string[] = []
  readonly cancelled: string[] = []
  readonly ctx: CommandContext
  #pending: Set<string>
  #steps: SentStep[] = []

  /** 按调用先后排队的落盘。读它之前先把队列发完，顺序和真实编辑器一致 */
  get commits(): CommitRecord[] {
    this.#flush()
    return this.#commitList
  }

  /** pending：正文已经改进树里、还没发给后端的块 */
  constructor(tree: BlockNodeView[], cursor: { blockId: string; offset: number } | null = null, pending: readonly string[] = []) {
    this.tree = tree
    this.cursor = cursor
    this.#pending = new Set(pending)
    ;(globalThis as unknown as Record<string, unknown>)[PORT_KEY] = this
    // smartPaste 等一帧再放光标；这里不等，当场放
    const host = globalThis as unknown as { requestAnimationFrame?: (callback: () => void) => number }
    host.requestAnimationFrame ??= (callback) => {
      callback()
      return 0
    }
    this.ctx = {
      workspace: 'workspace',
      documentId: 'document',
      getTree: () => this.tree,
      setTreeSync: (updater) => {
        this.tree = updater(this.tree)
      },
      cancelPendingSave: (blockId) => {
        this.#pending.delete(blockId)
        this.cancelled.push(blockId)
      },
      takePendingSave: (blockId) => {
        if (!this.#pending.delete(blockId)) return null
        this.taken.push(blockId)
        return this.contentOf(blockId)
      },
      // 和 WemEditor 一样：待发的正文先作为一步 update 发出去
      flushPendingSave: (blockId) => {
        if (!this.#pending.delete(blockId)) return
        const content = this.contentOf(blockId)
        this.#queue.push({
          label: `content:${blockId}`,
          send: () => {
            this.#steps.push({ method: 'updateBlock', blockId, change: { content } })
            return Promise.resolve({} as DocumentSnapshot)
          },
        })
      },
      commit: (label, send) => {
        this.#queue.push({ label, send })
      },
      focus: (blockId, offset, options) => {
        this.focus.push({ blockId, offset, soon: options?.soon === true })
      },
    }
  }

  contentOf(blockId: string): string {
    return findBlockById(this.tree, blockId)?.content ?? ''
  }

  /** 把排队的 send 按先后跑一遍，每一步发出的那件事记进 commits */
  #flush(): void {
    const queued = this.#queue
    this.#queue = []
    for (const { label, send } of queued) {
      const from = this.#steps.length
      void send(null)
      const step = this.#steps[from]
      if (step) this.#commitList.push({ label, step })
    }
  }

  /** 替身模块调它：命令发往后端的那一步，args 去掉了工作空间、文档和版本号 */
  record(method: string, args: unknown[]): void {
    const [first, second, third] = args
    switch (method) {
      case 'updateBlock':
        this.#steps.push({ method, blockId: first as string, change: second as BlockChange })
        break
      case 'insertBlock':
        this.#steps.push({ method, at: first as Position, block: second as BlockNodeView })
        break
      case 'insertManyBlocks':
        this.#steps.push({ method, at: second as Position, blocks: third as BlockNodeView[] })
        break
      case 'moveBlock':
        this.#steps.push({ method, blockId: first as string, to: second as Position })
        break
      case 'deleteBlock':
        this.#steps.push({ method, blockId: first as string })
        break
    }
  }
}