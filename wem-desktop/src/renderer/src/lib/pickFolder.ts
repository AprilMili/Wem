/**
 * 选文件夹并把它打开成一个工作台
 *
 * 一次「打开文件夹」要落到三处，少一处用户看到的就是「点了没反应」：上下文切到这个工作台、
 * 会话载入这个文件夹的、知识库打开这个文件夹的——三处都在 open 里一起做（lib/enterContext）。
 * 失败必须看得见：对话框打不开、打不开都要报出来，不许静默。
 *
 * 依赖从参数进来（对话框、打开动作、报错出口），所以这段能用假的走一遍——
 * 静默失败正是这类函数最容易犯的错，值得单测盯着。
 */

export interface PickFolderDeps {
  /** 弹系统的目录选择框；取消返回 null */
  pickPath(): Promise<string | null>
  /** 选中之后要做的事（打开成工作台：上下文、会话、知识库一起换）；失败可以抛 */
  open(directory: string): Promise<void>
  /** 报错出口：console + 界面提示都由调用方决定 */
  report(message: string): void
}

export type PickFolderResult = 'picked' | 'cancelled' | 'failed'

export async function pickAndOpenFolder(deps: PickFolderDeps): Promise<PickFolderResult> {
  let path: string | null
  try {
    path = await deps.pickPath()
  } catch (error) {
    deps.report(`打开文件夹对话框失败：${describe(error)}`)
    return 'failed'
  }
  if (path === null || path === '') return 'cancelled'

  try {
    await deps.open(path)
  } catch (error) {
    deps.report(`打不开文件夹 ${path}：${describe(error)}`)
    return 'failed'
  }
  return 'picked'
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}
