/**
 * 知识库的纯逻辑：把 daemon 列出的已打开工作空间分成全局与工作台两类、定下右侧显示的全局知识库，
 * 打开个人空间那个全局知识库（没初始化过就当场初始化），以及初始化新知识库时的默认名字与名字校验。
 *
 * 不碰网络也不碰 store，node --test 直接跑；workspaceStore 把真实 RPC 接上。
 */

import type { WorkspaceInfoView } from '@/api/generated/WorkspaceInfoView'
import { parentDir, relativeSegments, sameFolder } from '../lib/paths.ts'

/** 一个打开着的知识库（界面上叫知识库，接口里叫工作空间） */
export interface KnowledgeBase {
  /** daemon 给的句柄；文档、@ 引用、命令面板都带着它调接口，只在这一回 daemon 进程里有效 */
  id: string
  /** 根目录的规范路径（daemon 给的） */
  root: string
  /** 文件夹的名字，左侧工作台区块里显示 */
  name: string
  /** 归属：个人空间那条路径下的是全局，其余在工作台的某个文件夹里 */
  scope: KnowledgeScope
}

export type KnowledgeScope =
  | { kind: 'global' }
  /** folder 是它所在的那个工作台文件夹：工作台里发现或建出来的归那个工作台；认不出来的退回根目录的上一层 */
  | { kind: 'workbench'; folder: string }

/** 初始化新知识库时默认建的子文件夹名：建在工作台文件夹底下，不往工作台的根上写 .wem */
export const DEFAULT_KNOWLEDGE_FOLDER = 'WemNotes'

/**
 * 全局那个排最前，其余的保持 daemon 给的顺序（按根路径排）。
 * workbenchOf 记着哪些根是在哪个工作台文件夹里认出来的（发现到的、初始化出来的），归那个文件夹；
 * 没记过的（比如 daemon 照旧记录恢复出来的）退回它所在的文件夹——根目录的上一层。
 */
export function toKnowledgeBases(
  listed: WorkspaceInfoView[],
  personalDir: string,
  workbenchOf: ReadonlyMap<string, string> = new Map(),
): KnowledgeBase[] {
  const bases = listed.map(
    (workspace): KnowledgeBase => ({
      id: workspace.id,
      root: workspace.root,
      name: workspace.name,
      scope: isPersonalRoot(workspace.root, personalDir)
        ? { kind: 'global' }
        : { kind: 'workbench', folder: workbenchOf.get(workspace.root) ?? parentDir(workspace.root) },
    }),
  )
  return [
    ...bases.filter((base) => base.scope.kind === 'global'),
    ...bases.filter((base) => base.scope.kind !== 'global'),
  ]
}

function isPersonalRoot(root: string, personalDir: string): boolean {
  // 个人空间路径是用户填的，根是 daemon 规范化后的：按路径段比（Windows 不分大小写，两种分隔符都认）
  return personalDir !== '' && relativeSegments(personalDir, root)?.length === 0
}

export interface Selection {
  /** 全局知识库的句柄；没有全局时是 null */
  current: string | null
  /** 全局知识库的根目录；同上 */
  root: string | null
}

/** 右侧面板只认全局知识库：列表里有它就用它，没有就是 null */
export function pickGlobal(list: KnowledgeBase[]): Selection {
  const chosen = list.find((base) => base.scope.kind === 'global')
  return chosen === undefined ? { current: null, root: null } : { current: chosen.id, root: chosen.root }
}

/** 当前工作台里的知识库：只认 scope 归这个工作台的；全局那个永不进这个区块。 */
export function basesInWorkbench(list: KnowledgeBase[], workbench: string | null): KnowledgeBase[] {
  if (workbench === null) return []
  return list.filter(
    (base) =>
      base.scope.kind === 'workbench' &&
      sameFolder(base.scope.folder, workbench) &&
      !sameFolder(base.root, workbench),
  )
}

/** 一块知识库在左侧区块里显示在哪个相对位置：相对工作台的子路径（工作台根自身不算知识库） */
export function workbenchRelativeLabel(base: KnowledgeBase, workbench: string): string {
  const rel = relativeSegments(workbench, base.root)
  if (rel === null || rel.length === 0) return base.root
  return rel.join('/')
}

/** 收录弹框能选的目标：全局那个，加上当前工作台里的全部知识库 */
export function basesForCollect(list: KnowledgeBase[], workbench: string | null): KnowledgeBase[] {
  const globals = list.filter((base) => base.scope.kind === 'global')
  const inWorkbench = basesInWorkbench(list, workbench).filter((base) => base.scope.kind !== 'global')
  return [...globals, ...inWorkbench]
}

/** 根目录包住这个文件的那些知识库，嵌套时最深的（离文件最近的）排最前；一篇文档属于离它最近的那个 */
export function basesContaining(list: KnowledgeBase[], file: string): KnowledgeBase[] {
  return list
    .filter((base) => {
      const segments = relativeSegments(base.root, file)
      return segments !== null && segments.length > 0
    })
    .sort((a, b) => b.root.length - a.root.length)
}

/** 初始化时新建的子文件夹名字：不合法给一句人话，合法是 null */
export function checkKnowledgeFolderName(name: string): string | null {
  if (name === '') return '名字不能为空'
  if (name.startsWith('.')) return '名字不能以点开头：带点的文件夹不会被认成知识库'
  if (/[\\/]/.test(name)) return '名字里不能带斜杠：只能建一个子文件夹'
  return null
}

// ─── 打开全局知识库 ────────────────────────────────────────────────

export interface OpenOrInitDeps {
  /** daemon 的 workspaces.open：只读，文件夹在但它还没初始化过时回 -32004 */
  open(path: string): Promise<WorkspaceInfoView>
  /** daemon 的 workspaces.init：建 .wem 并打开，已经初始化过的是幂等的 */
  init(path: string): Promise<WorkspaceInfoView>
  /** 这个错误是不是「文件夹在、但还不是知识库」 */
  isNotInitialized(error: unknown): boolean
}

/**
 * 打开一个路径上的知识库；它还没初始化过（open 回 -32004）就当场初始化。
 * 只给个人空间那条路径用：那是我们自己的数据目录。工作台文件夹可能是别人的仓库，不自动建（见 initIn）。
 */
export async function openOrInit(deps: OpenOrInitDeps, path: string): Promise<WorkspaceInfoView> {
  try {
    return await deps.open(path)
  } catch (error) {
    if (!deps.isNotInitialized(error)) throw error
    return await deps.init(path)
  }
}