/**
 * 上下文模型（纯函数）：个人空间与工作台是同一种东西——一个上下文，只差有没有用户选的路径
 *
 * 同一时刻只有一个（contextStore 持有）；布局文档按上下文各存一份窗口布局，键由这里算。
 * 不碰 Electron、不碰 store，node --test 里直接验。
 */

export type Context = { kind: 'personal' } | { kind: 'workbench'; folder?: string }

export type ContextKind = Context['kind']

/** 布局文档里每个上下文那份窗口布局的键：个人空间固定；工作台按文件夹，还没选文件夹的是空的那个 */
export function contextKeyOf(context: Context): string {
  if (context.kind === 'personal') return 'personal'
  return context.folder === undefined ? 'workbench' : `workbench:${context.folder}`
}

/** 这个上下文对应的文件夹：个人空间是它的数据路径，工作台是用户打开的文件夹；没有就是 null */
export function folderOfContext(context: Context, personalDir: string): string | null {
  if (context.kind === 'personal') return personalDir === '' ? null : personalDir
  return context.folder === undefined || context.folder === '' ? null : context.folder
}