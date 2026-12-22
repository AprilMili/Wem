/**
 * 后台任务输出的只读视图
 *
 * 清单不在客户端攒：任务行来自会话的 roster（`session.subscribe` 的快照与
 * `session.metadata` 推送里的 `roster.tasks`）。输出只有按 id 读这一条路：
 * `session.task_output(session_id, task_id, offset)`——`offset` 是**字符**偏移
 * （daemon 侧按 `.chars()` 跳），每次返回 offset 之后的一段，所以界面按 offset
 * 轮询增量，不做全量重拉。
 *
 * 协议上没有任务输出的推送；任务行的状态（`RosterEntry.status`，枚举）、起止时间与退出码
 * 都在名册里，不用自己量、不用猜状态字串。
 */

import type { TaskOutputResultView } from './generated/TaskOutputResultView'
import { rpcMethods } from './generated/rpcMethods'
import { wsClient } from './wsClient'

/** 读一段任务输出；offset 为 null 表示从头读（首拉） */
export function readTaskOutput(
  sessionId: string,
  taskId: string,
  offset: number | null,
): Promise<TaskOutputResultView> {
  return wsClient.rpc<TaskOutputResultView>(rpcMethods.session_task_output, {
    session_id: sessionId,
    task_id: taskId,
    offset,
  })
}
