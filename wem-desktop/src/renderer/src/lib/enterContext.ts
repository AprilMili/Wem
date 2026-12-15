/**
 * 切上下文的全部副作用，一个出口：活动栏、工作台切换器、打开文件夹、改个人空间路径都走这里
 *
 *   1. contextStore 切过去（记下工作台列表、换当前文件夹）；
 *   2. 会话那条线：载入这个文件夹的会话，接管最近一条（agentStore.openFolder）；
 *   3. 知识库那条线：知识库是全局的那一个（个人空间路径下的 .wem），跟在哪个上下文无关，
 *      没开过就开；开不了记在 workspaceStore.error，由右侧的知识库视图显示。
 * 侧边栏与窗口区的标签不用管：它们各自按上下文取自己那份。
 */

import { useAgentStore } from '@/stores/agentStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { folderOfContext } from '@/layout/contextModel'
import type { Context } from '@/layout/contextModel'
import { useContextStore } from '@/layout/contextStore'

export async function enterContext(context: Context): Promise<void> {
  useContextStore.getState().activate(context)
  const folder = folderOfContext(context, useContextStore.getState().personalDir)
  if (folder !== null) await useAgentStore.getState().openFolder(folder)
  const personalDir = useContextStore.getState().personalDir
  if (personalDir !== '' && useWorkspaceStore.getState().current === null) {
    await useWorkspaceStore.getState().open(personalDir).catch(() => undefined)
  }
}