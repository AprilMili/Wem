/**
 * 知识库的接口：工作空间、文档和块都从这里读写。
 *
 * 工作空间是一个文件夹，由 daemon 打开，交回一个句柄。下面每个方法都把句柄当第一个参数
 * 显式带着，这里不藏一个「当前工作空间」；句柄只在这一回 daemon 进程里有效。
 *
 * 打开一篇文档拿到整棵树和版本号。每一次改动都可以带上版本号，交回改完的树和新的
 * 版本号。文档在调用方读过之后被别人改过，带上旧版本号的改动会被拒绝，见 isStale。
 *
 * 不在知识库里的单文件文档没有句柄：按路径打开、按路径整棵树存回去，收录之后才进工作空间。
 */
import type { BlockLookupView } from './generated/BlockLookupView'
import type { BlockSearchView } from './generated/BlockSearchView'
import type { DiscoveredWorkspaceView } from './generated/DiscoveredWorkspaceView'
import type { DocumentChangeNotification } from './generated/DocumentChangeNotification'
import type { DocumentList } from './generated/DocumentList'
import type { BlocksFromMarkdownResult } from './generated/BlocksFromMarkdownResult'
import type { BlocksToMarkdownResult } from './generated/BlocksToMarkdownResult'
import { rpcMethods, rpcNotifications } from './generated/rpcMethods'
import { RpcError, wsClient } from './wsClient'
import type { BlockChange } from './generated/BlockChange'
import type { BlockNodeView } from './generated/BlockNodeView'
import type { DocTreeView } from './generated/DocTreeView'
import type { DocumentSnapshot } from './generated/DocumentSnapshot'
import type { DocumentSummary } from './generated/DocumentSummary'
import type { Position } from './generated/Position'
import type { SearchHitView } from './generated/SearchHitView'
import type { WorkspaceInfoView } from './generated/WorkspaceInfoView'

// ─── 工作空间 ────────────────────────────────────────────────────────

/** 打开着的知识库，按文件夹路径排。 */
export function listWorkspaces(): Promise<WorkspaceInfoView[]> {
  return wsClient
    .rpc<{ workspaces: WorkspaceInfoView[] }>(rpcMethods.workspaces_list)
    .then((result) => result.workspaces)
}

/** 打开一个文件夹成为工作空间。文件夹必须已经在；已经打开着的交回原来的句柄。 */
export function openWorkspace(path: string): Promise<WorkspaceInfoView> {
  return wsClient
    .rpc<{ workspace: WorkspaceInfoView }>(rpcMethods.workspaces_open, { path })
    .then((result) => result.workspace)
}

/**
 * 在一个已经存在的文件夹里建 .wem，把它初始化成知识库；已经初始化过的直接打开，重复调用安全。
 * 文件夹不存在、或者不是一个文件夹回 -32602。
 */
export function initWorkspace(path: string): Promise<WorkspaceInfoView> {
  return wsClient
    .rpc<{ workspace: WorkspaceInfoView }>(rpcMethods.workspaces_init, { path })
    .then((result) => result.workspace)
}

/**
 * 在一个文件夹的树里找出全部带 .wem 的子文件夹，按路径排。只找，不打开它们；
 * 交回的路径可以直接给 openWorkspace。文件夹不存在、或者不是一个文件夹回 -32602。
 */
export function discoverWorkspaces(path: string): Promise<DiscoveredWorkspaceView[]> {
  return wsClient
    .rpc<{ workspaces: DiscoveredWorkspaceView[] }>(rpcMethods.workspaces_discover, { path })
    .then((result) => result.workspaces)
}

/**
 * 关掉一个打开着的工作空间（只放句柄，不删磁盘）。切换工作台时关掉旧工作台里的那些；
 * 全局那个不关。
 */
export function closeWorkspace(workspace: string): Promise<void> {
  return wsClient.rpc<void>(rpcMethods.workspaces_close, { workspace })
}

// ─── 文档 ────────────────────────────────────────────────────────

/** 工作空间里的全部文档，按所在的路径排（只要文档、不要文件夹清单时用这个薄的）。 */
export function listDocuments(workspace: string): Promise<DocumentSummary[]> {
  return wsClient
    .rpc<DocumentList>(rpcMethods.documents_list, { workspace })
    .then((result) => result.documents)
}

/** 工作空间里的文档与文件夹（含空文件夹）：文档树按这两份合出树。 */
export function listDocumentsAndFolders(workspace: string): Promise<DocumentList> {
  return wsClient.rpc<DocumentList>(rpcMethods.documents_list, { workspace })
}

/** 在工作空间里建一个文件夹（可多级，父目录一起建）；已存在或路径不合法回 -32602。 */
export function createFolder(workspace: string, path: string): Promise<void> {
  return wsClient.rpc<void>(rpcMethods.folders_create, { workspace, path })
}

/** 删一个空文件夹；里面有文档或子文件夹回 -32602，并点名有什么。 */
export function deleteFolder(workspace: string, path: string): Promise<void> {
  return wsClient.rpc<void>(rpcMethods.folders_delete, { workspace, path })
}

/** 打开一篇文档。 */
export function openDocument(workspace: string, docId: string): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_get, { workspace, doc_id: docId })
}

/**
 * 新建一篇空文档。folder 是相对工作空间根的文件夹，空串就是根；文件夹不在会一并建出来。
 */
export function createDocument(
  workspace: string,
  title: string,
  folder = '',
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_create, { workspace, title, folder })
}

/** 改标题（带 folder 时顺带换文件夹；文件名跟着标题走）。 */
export function renameDocument(
  workspace: string,
  docId: string,
  title: string,
  version?: string | null,
  folder?: string,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_rename, {
    workspace,
    doc_id: docId,
    title,
    version,
    folder,
  })
}

/**
 * 打开一篇不在知识库里的单文件文档（按路径，不查索引）。路径上不是一篇文档回 -32001。
 */
export function openDocumentFile(path: string): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_open_file, { path })
}

/**
 * 把一篇不在知识库里的单文件文档整棵树存回原文件。带上读到的 version，文件此后被别人改过就回 -32002。
 */
export function saveDocumentFile(
  path: string,
  document: DocTreeView,
  version: string,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_save_file, { path, document, version })
}

/**
 * 把一篇不在知识库里的文档移进工作空间的一个文件夹，文件名按标题定；交回收录之后的这一篇。
 * folder 是相对工作空间根的文件夹，空串就是根。
 */
export function collectDocument(
  workspace: string,
  folder: string,
  path: string,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.documents_collect, { workspace, folder, path })
}

// ─── 块 ─────────────────────────────────────────────────────────

/** 插入一个块，连同它的子块。block 的 id 由调用方生成。 */
export function insertBlock(
  workspace: string,
  docId: string,
  at: Position,
  block: BlockNodeView,
  version?: string | null,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.blocks_insert, {
    workspace,
    doc_id: docId,
    at,
    block,
    version,
  })
}

/** 一批块按数组顺序插在同一个位置（整批要么全进要么不进）；一次版本号、一条 Changed。 */
export function insertManyBlocks(
  workspace: string,
  docId: string,
  version: string | null,
  at: Position,
  blocks: BlockNodeView[],
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.blocks_insert_many, {
    workspace,
    doc_id: docId,
    version,
    at,
    blocks,
  })
}

/**
 * 改一个块。没给的地方不动，content 和 reference 给 null 是清掉。
 * set_props 设属性，remove_props 删属性，先后按这个顺序。
 */
export function updateBlock(
  workspace: string,
  docId: string,
  blockId: string,
  change: BlockChange,
  version?: string | null,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.blocks_update, {
    workspace,
    doc_id: docId,
    block_id: blockId,
    change,
    version,
  })
}

/** 把一个块连同子块挪到别的位置。 */
export function moveBlock(
  workspace: string,
  docId: string,
  blockId: string,
  to: Position,
  version?: string | null,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.blocks_move, {
    workspace,
    doc_id: docId,
    block_id: blockId,
    to,
    version,
  })
}

/** 删掉一个块，连同它的子块。 */
export function deleteBlock(
  workspace: string,
  docId: string,
  blockId: string,
  version?: string | null,
): Promise<DocumentSnapshot> {
  return wsClient.rpc<DocumentSnapshot>(rpcMethods.blocks_delete, {
    workspace,
    doc_id: docId,
    block_id: blockId,
    version,
  })
}

/**
 * 搜正文。docId 给了就只搜那一篇。最多回 limit 条，后端另有自己的上限。
 * 命中带回正文，界面直接拿它显示。
 */
export function searchBlocks(
  workspace: string,
  query: string,
  docId?: string,
  limit?: number,
): Promise<SearchHitView[]> {
  return wsClient
    .rpc<BlockSearchView>(rpcMethods.blocks_search, { workspace, query, doc_id: docId, limit })
    .then((result) => result.hits)
}

// ─── 块与 Markdown ───────────────────────────────────────────────

/**
 * 几个块写成 Markdown，连子块。复制、导出走这里：块和文字的换算只有内核一份。
 * 不碰文档，所以不要句柄。
 */
export function blocksToMarkdown(blocks: BlockNodeView[]): Promise<string> {
  return wsClient
    .rpc<BlocksToMarkdownResult>(rpcMethods.blocks_to_markdown, { blocks })
    .then((result) => result.markdown)
}

/**
 * 一段 Markdown 写成块序列，连子块，块的 ID 都是新的。粘贴、导入走这里。
 * 解析出来的树不合规时请求被拒绝，交回 -32602。
 */
export function blocksFromMarkdown(markdown: string): Promise<BlockNodeView[]> {
  return wsClient
    .rpc<BlocksFromMarkdownResult>(rpcMethods.blocks_from_markdown, { markdown })
    .then((result) => result.blocks)
}

// ─── 通知 ────────────────────────────────────────────────────────

/** document.changed 和 document.deleted 带的参数：哪个工作空间里的哪一篇。 */
export type DocumentEvent = DocumentChangeNotification

export function isDocumentEvent(params: unknown): params is DocumentEvent {
  if (typeof params !== 'object' || params === null) return false
  const { workspace, doc_id } = params as Record<string, unknown>
  return typeof workspace === 'string' && typeof doc_id === 'string'
}

/** 一篇文档变了：新建、改标题、换了文件夹、改了内容。参数见 DocumentEvent。 */
export const DOCUMENT_CHANGED = rpcNotifications.document_changed
/** 一篇文档被删了。参数见 DocumentEvent。 */
export const DOCUMENT_DELETED = rpcNotifications.document_deleted

/**
 * 按 ID 找块：它所在的文档，和块本身。给悬浮预览和失效引用检查用。
 * 找不到的块交回 block 为 null。
 */
export function lookupBlocks(workspace: string, blockIds: string[]): Promise<BlockLookupView[]> {
  return wsClient
    .rpc<{ blocks: BlockLookupView[] }>(rpcMethods.blocks_lookup, { workspace, block_ids: blockIds })
    .then((result) => result.blocks)
}

// ─── 错误 ────────────────────────────────────────────────────────

// 后端 jsonrpc.rs 里定的错误码。句柄不对也是 -32001：那个工作空间没有打开
const NOT_FOUND = -32001
const STALE = -32002
// 文件夹在，但还不是工作空间
const NOT_INITIALIZED = -32004
const INVALID_PARAMS = -32602

/** 文档在调用方读过之后被别人改过，这一步没有保存。重新打开再 redo。 */
export function isStale(error: unknown): boolean {
  return error instanceof RpcError && error.code === STALE
}

/** 要改的文档或块已经不在了，或者它所在的工作空间已经关掉了。 */
export function isNotFound(error: unknown): boolean {
  return error instanceof RpcError && error.code === NOT_FOUND
}

/** 要打开的文件夹还没有初始化：它在，但还不是知识库。 */
export function isNotInitialized(error: unknown): boolean {
  return error instanceof RpcError && error.code === NOT_INITIALIZED
}

/** 请求参数不对：这里是文件夹不存在，或者它不是一个文件夹。 */
export function isBadRequest(error: unknown): boolean {
  return error instanceof RpcError && error.code === INVALID_PARAMS
}
